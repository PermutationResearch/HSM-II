//! Governed MCP byte transports (stdio child + streamable-HTTP subset) —
//! bead `hsm-nanocodex-mcp-tool-search-ls8`.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Behavioral reference: nanocodex `crates/nanocodex-mcp/src/client.rs`
//! (`connect`/`finish_startup` over rmcp's `TokioChildProcess` and
//! `StreamableHttpClientTransport`), pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Governed modifications from upstream:**
//! - **Cleared child environment.** Upstream's stdio child inherits the whole
//!   parent environment. Here the child starts from `env_clear()` plus ONLY
//!   the configured variables and the parent `PATH` (to resolve the
//!   configured command); ambient credentials in the Company OS process can
//!   never leak into an MCP server. `kill_on_drop` reaps the child with the
//!   connection.
//! - **Bounded lines and bodies.** Every stdio line and HTTP body is capped
//!   at [`MCP_MAX_RESULT_BYTES`]; over-bound traffic fails closed.
//! - **Bounded Streamable HTTP.** Single JSON responses and finite
//!   `text/event-stream` responses are accepted (plus 202/204 for
//!   notifications). SSE data is read under the same byte bound as JSON and
//!   only the JSON-RPC event matching the request id is accepted. The
//!   server-issued `mcp-session-id` header is captured after `initialize` and
//!   echoed on every later request. This behavior is pinned by the in-repo
//!   fixtures; interop with additional real-world servers remains part of the
//!   bead's monolith-integration evidence.
//! - **Secrets by explicit reference only.** [`parse_mcp_servers_config`]
//!   accepts `bearer_token_env` / `header_envs` indirections and has no
//!   inline secret fields; resolution happens once at connect.
//! - **Sandboxed stdio admission.** Both registered and explicitly configured
//!   stdio launches require an attested, root-owned native executable and a
//!   deny-default macOS Seatbelt profile. Unsupported platforms and package
//!   manager launchers fail closed. Test fixtures alone use a direct child.
//!
//! **Accepted tradeoff:** after a mid-request transport error or timeout the
//! protocol session stays in-flight and every later call on that connection
//! fails with `RequestInFlight`. That is deliberate: it prevents pairing a
//! late or stale response with the wrong request. A connection dies on its
//! first such error; recovery is a fresh discovery, never a resync guess.
//!
//! The protocol state machine itself lives in
//! [`hsm_agent_tools::mcp_protocol`]; these transports only move its bytes.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hsm_agent_tools::mcp_config::{McpBuilder, McpServer, McpServerSet, McpTransport};
use hsm_agent_tools::mcp_protocol::{
    deferred_entries_for_page, McpClientSession, McpPromptGetResult, McpPromptsPage,
    McpResourceReadResult, McpResourcesPage, McpToolCallResult, McpToolsPage, MCP_MAX_RESULT_BYTES,
};
use hsm_agent_tools::tool_search::DeferredToolEntry;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

use super::mcp_discovery::{McpDiscovery, McpDiscoveryStarter, McpToolCaller};

const CLIENT_NAME: &str = "hsm-company-os";
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// stdio transport
// ---------------------------------------------------------------------------

struct StdioIo {
    // Held so the child is killed and reaped when the connection drops.
    _child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    session: McpClientSession,
}

/// One connected stdio MCP server; cheap to share, one request at a time.
pub struct StdioMcpConnection {
    io: tokio::sync::Mutex<StdioIo>,
    tool_timeout: Duration,
}

/// Launches a stdio MCP server under the governed environment posture, runs
/// the handshake and paged discovery, and returns the filtered entries plus
/// the live connection.
///
/// # Errors
///
/// Launch, timeout, protocol, or bound violations as messages.
#[cfg(test)]
async fn connect_stdio(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
) -> Result<(Vec<DeferredToolEntry>, Arc<StdioMcpConnection>), String> {
    connect_stdio_inner(server_name, config, protocol_version, None).await
}

/// Registered stdio is an untrusted executable. Its trust digest includes the
/// executable bytes and argv, and it can run only under an OS sandbox.
pub(crate) async fn connect_registered_stdio(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
    expected_digest: &str,
) -> Result<(Vec<DeferredToolEntry>, Arc<StdioMcpConnection>), String> {
    connect_stdio_inner(server_name, config, protocol_version, Some(expected_digest)).await
}

/// Returns the canonical native executable and its content-bound launch digest.
/// Package-manager launchers and scripts cannot attest the code they execute.
pub(crate) fn registered_stdio_artifact(
    command: &str,
    args: &[String],
) -> Result<(PathBuf, String), String> {
    let path = Path::new(command);
    if !path.is_absolute() {
        return Err("registered stdio requires an absolute native executable path; npx/uvx package names are not artifact attestations".into());
    }
    if !cfg!(target_os = "macos") {
        return Err(
            "registered stdio requires an enforced OS sandbox; this platform is unsupported".into(),
        );
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("registered stdio executable cannot be resolved: {error}"))?;
    if canonical != path {
        return Err("registered stdio executable must be a canonical path without symlinks".into());
    }
    let metadata = std::fs::metadata(&canonical)
        .map_err(|error| format!("registered stdio executable cannot be inspected: {error}"))?;
    if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
        return Err("registered stdio executable must be a regular file at most 128 MiB".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for component in canonical.ancestors() {
            let part = std::fs::metadata(component)
                .map_err(|error| format!("registered stdio path cannot be inspected: {error}"))?;
            if part.uid() != 0 || part.mode() & 0o022 != 0 {
                return Err(format!(
                    "registered stdio requires a root-owned, non-writable executable path: {}",
                    component.display()
                ));
            }
        }
        if metadata.mode() & 0o111 == 0 {
            return Err("registered stdio executable is not executable".into());
        }
    }
    let bytes = std::fs::read(&canonical)
        .map_err(|error| format!("registered stdio executable cannot be read: {error}"))?;
    if bytes.starts_with(b"#!") {
        return Err("registered stdio scripts cannot attest their interpreter or imports".into());
    }
    #[cfg(target_os = "macos")]
    if !matches!(
        bytes.get(..4),
        Some(
            [0xfe, 0xed, 0xfa, 0xcf]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        )
    ) {
        return Err("registered stdio requires a native Mach-O executable".into());
    }
    let descriptor = serde_json::to_vec(&(
        canonical.to_string_lossy(),
        args,
        format!("{:x}", Sha256::digest(&bytes)),
    ))
    .map_err(|error| format!("registered stdio descriptor cannot be encoded: {error}"))?;
    Ok((
        canonical,
        format!("sha256:{:x}", Sha256::digest(descriptor)),
    ))
}

fn registered_stdio_command(
    executable: &Path,
    args: &[String],
) -> Result<tokio::process::Command, String> {
    #[cfg(target_os = "macos")]
    {
        if !Path::new("/usr/bin/sandbox-exec").is_file() {
            return Err("registered stdio requires macOS sandbox-exec".into());
        }
        let escaped = executable
            .to_str()
            .ok_or("registered stdio executable path must be UTF-8")?
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let traversal = executable
            .ancestors()
            .skip(1)
            .map(|path| {
                let path = path
                    .to_string_lossy()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                format!("(allow file-read* (literal \"{path}\"))")
            })
            .collect::<Vec<_>>()
            .join(" ");
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow sysctl-read) \
             (allow file-read-metadata) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr/lib\") \
               (subpath \"/Library/Apple/System\") (literal \"{escaped}\") \
               (literal \"/dev/null\")) \
             {traversal} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{escaped}\")) \
             (deny network*)"
        );
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-p")
            .arg(profile)
            .arg(executable)
            .args(args)
            .current_dir("/");
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (executable, args);
        Err("registered stdio requires an enforced OS sandbox; this platform is unsupported".into())
    }
}

async fn connect_stdio_inner(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
    expected_digest: Option<&str>,
) -> Result<(Vec<DeferredToolEntry>, Arc<StdioMcpConnection>), String> {
    let McpTransport::Stdio {
        command,
        args,
        env,
        cwd,
    } = config.transport()
    else {
        return Err(format!("MCP server `{server_name}` is not a stdio server"));
    };
    let mut child_command = if let Some(expected_digest) = expected_digest {
        let (executable, actual_digest) = registered_stdio_artifact(command, args)?;
        if actual_digest != expected_digest {
            return Err(
                "registered stdio executable bytes or launch arguments changed since trust".into(),
            );
        }
        registered_stdio_command(&executable, args)?
    } else {
        #[cfg(not(test))]
        return Err("stdio MCP launch requires an attested sandboxed executable".into());
        #[cfg(test)]
        {
            let mut command_line = tokio::process::Command::new(command);
            command_line.args(args);
            command_line
        }
    };
    child_command
        .env_clear()
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    // Parent PATH first (to resolve the configured command), then the
    // configured environment — so an operator-narrowed PATH wins over the
    // parent's (independent-review N2).
    if let Ok(path) = std::env::var("PATH") {
        child_command.env("PATH", path);
    }
    child_command.envs(env);
    if let Some(cwd) = cwd {
        child_command.current_dir(cwd);
    }
    let mut child = child_command
        .spawn()
        .map_err(|error| format!("failed to launch MCP server `{server_name}`: {error}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("MCP server `{server_name}` has no stdin pipe"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("MCP server `{server_name}` has no stdout pipe"))?;
    let session = McpClientSession::new(protocol_version, CLIENT_NAME, CLIENT_VERSION)
        .map_err(|error| error.to_string())?;
    let mut io = StdioIo {
        _child: child,
        stdin,
        reader: BufReader::new(stdout),
        session,
    };

    let entries = tokio::time::timeout(config.startup_timeout_duration(), async {
        let request = io.session.initialize_request().map_err(stringify)?;
        let response = stdio_round_trip(&mut io, &request).await?;
        io.session.accept_initialize(&response).map_err(stringify)?;
        let notification = io.session.initialized_notification().map_err(stringify)?;
        stdio_write_line(&mut io.stdin, &notification).await?;
        discover_pages(server_name, config, &mut io).await
    })
    .await
    .map_err(|_| {
        format!(
            "MCP startup for `{server_name}` exceeded {:.1} seconds",
            config.startup_timeout_duration().as_secs_f64()
        )
    })??;

    Ok((
        entries,
        Arc::new(StdioMcpConnection {
            io: tokio::sync::Mutex::new(io),
            tool_timeout: config.tool_timeout_duration(),
        }),
    ))
}

/// Runs the cursor-paginated `tools/list` discovery loop over stdio.
async fn discover_pages(
    server_name: &str,
    config: &McpServer,
    io: &mut StdioIo,
) -> Result<Vec<DeferredToolEntry>, String> {
    let mut entries = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let request = io
            .session
            .tools_list_request(cursor.as_deref())
            .map_err(stringify)?;
        let response = stdio_round_trip(io, &request).await?;
        let page = io.session.accept_tools_list(&response).map_err(stringify)?;
        entries.extend(deferred_entries_for_page(config, server_name, &page));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(entries)
}

async fn stdio_round_trip(io: &mut StdioIo, request: &Value) -> Result<Value, String> {
    stdio_write_line(&mut io.stdin, request).await?;
    stdio_read_line(&mut io.reader).await
}

async fn stdio_write_line(stdin: &mut ChildStdin, message: &Value) -> Result<(), String> {
    let mut line = serde_json::to_vec(message)
        .map_err(|error| format!("failed to encode MCP request: {error}"))?;
    line.push(b'\n');
    stdin
        .write_all(&line)
        .await
        .map_err(|error| format!("failed to write to the MCP server: {error}"))?;
    stdin
        .flush()
        .await
        .map_err(|error| format!("failed to flush the MCP server pipe: {error}"))
}

/// Reads one newline-terminated JSON line, failing closed past the byte
/// bound rather than buffering an unbounded server reply.
async fn stdio_read_line(reader: &mut BufReader<ChildStdout>) -> Result<Value, String> {
    let mut line = Vec::new();
    let mut bounded = AsyncReadExt::take(&mut *reader, (MCP_MAX_RESULT_BYTES + 1) as u64);
    let read = bounded
        .read_until(b'\n', &mut line)
        .await
        .map_err(|error| format!("failed to read from the MCP server: {error}"))?;
    if read == 0 {
        return Err("the MCP server closed its stdout".to_owned());
    }
    if line.len() > MCP_MAX_RESULT_BYTES {
        return Err(format!(
            "MCP server line exceeds the {MCP_MAX_RESULT_BYTES}-byte bound"
        ));
    }
    serde_json::from_slice(&line)
        .map_err(|error| format!("MCP server line is not valid JSON: {error}"))
}

#[async_trait]
impl McpToolCaller for StdioMcpConnection {
    async fn call_tool(
        &self,
        remote_name: &str,
        arguments: Map<String, Value>,
    ) -> Result<McpToolCallResult, String> {
        let mut io = self.io.lock().await;
        tokio::time::timeout(self.tool_timeout, async {
            let request = io
                .session
                .tool_call_request(remote_name, arguments)
                .map_err(stringify)?;
            let response = stdio_round_trip(&mut io, &request).await?;
            io.session.accept_tool_call(&response).map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP tool {remote_name} exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }
}

impl StdioMcpConnection {
    /// Lists connector resources through the same strict, one-request-at-a-
    /// time session used for tools. The caller owns cursor pagination.
    pub async fn list_resources(&self, cursor: Option<&str>) -> Result<McpResourcesPage, String> {
        let mut io = self.io.lock().await;
        tokio::time::timeout(self.tool_timeout, async {
            let request = io
                .session
                .resources_list_request(cursor)
                .map_err(stringify)?;
            let response = stdio_round_trip(&mut io, &request).await?;
            io.session
                .accept_resources_list(&response)
                .map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP resources/list exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }

    /// Reads one connector resource URI.
    pub async fn read_resource(&self, uri: &str) -> Result<McpResourceReadResult, String> {
        let mut io = self.io.lock().await;
        tokio::time::timeout(self.tool_timeout, async {
            let request = io.session.resources_read_request(uri).map_err(stringify)?;
            let response = stdio_round_trip(&mut io, &request).await?;
            io.session
                .accept_resources_read(&response)
                .map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP resources/read exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }

    /// Lists connector prompts.
    pub async fn list_prompts(&self, cursor: Option<&str>) -> Result<McpPromptsPage, String> {
        let mut io = self.io.lock().await;
        tokio::time::timeout(self.tool_timeout, async {
            let request = io.session.prompts_list_request(cursor).map_err(stringify)?;
            let response = stdio_round_trip(&mut io, &request).await?;
            io.session.accept_prompts_list(&response).map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP prompts/list exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }

    /// Expands one named connector prompt.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<McpPromptGetResult, String> {
        let mut io = self.io.lock().await;
        tokio::time::timeout(self.tool_timeout, async {
            let request = io
                .session
                .prompts_get_request(name, arguments)
                .map_err(stringify)?;
            let response = stdio_round_trip(&mut io, &request).await?;
            io.session.accept_prompts_get(&response).map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP prompts/get exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }

    /// Responds to a server-originated elicitation request. This is a JSON-RPC
    /// response, not a new request, so it does not consume the client session's
    /// outstanding-request slot.
    pub async fn respond_to_elicitation(
        &self,
        request_id: u64,
        action: &str,
        content: Value,
    ) -> Result<(), String> {
        let response = McpClientSession::elicitation_response(request_id, action, content)
            .map_err(stringify)?;
        let mut io = self.io.lock().await;
        tokio::time::timeout(
            self.tool_timeout,
            stdio_write_line(&mut io.stdin, &response),
        )
        .await
        .map_err(|_| {
            format!(
                "MCP elicitation response exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })??;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Streamable-HTTP transport
// ---------------------------------------------------------------------------

/// One connected streamable-HTTP MCP server with bounded JSON and SSE reads.
pub struct HttpMcpConnection {
    client: reqwest::Client,
    url: String,
    headers: reqwest::header::HeaderMap,
    session_id: std::sync::Mutex<Option<String>>,
    session: tokio::sync::Mutex<McpClientSession>,
    tool_timeout: Duration,
}

/// Connects to a streamable-HTTP MCP server, resolving secret references
/// once, and runs the handshake and paged discovery.
///
/// # Errors
///
/// Resolution, transport, timeout, protocol, or bound violations.
pub async fn connect_http(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
) -> Result<(Vec<DeferredToolEntry>, Arc<HttpMcpConnection>), String> {
    connect_http_inner(server_name, config, protocol_version, None).await
}

/// Connects using addresses resolved and policy-checked by the registry.
/// Pinning the hostname to that exact set closes the DNS-rebinding window
/// between endpoint admission and reqwest's connection attempt.
pub async fn connect_http_resolved(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
    hostname: &str,
    addresses: &[SocketAddr],
) -> Result<(Vec<DeferredToolEntry>, Arc<HttpMcpConnection>), String> {
    connect_http_inner(
        server_name,
        config,
        protocol_version,
        Some((hostname, addresses)),
    )
    .await
}

async fn connect_http_inner(
    server_name: &str,
    config: &McpServer,
    protocol_version: &str,
    resolved_endpoint: Option<(&str, &[SocketAddr])>,
) -> Result<(Vec<DeferredToolEntry>, Arc<HttpMcpConnection>), String> {
    let McpTransport::StreamableHttp {
        url,
        bearer,
        headers,
    } = config.transport()
    else {
        return Err(format!("MCP server `{server_name}` is not an HTTP server"));
    };
    let mut resolved = reqwest::header::HeaderMap::new();
    for (name, source) in headers {
        let value = source.resolve()?;
        let name: reqwest::header::HeaderName = name
            .parse()
            .map_err(|error| format!("invalid HTTP header name `{name}`: {error}"))?;
        let mut value: reqwest::header::HeaderValue = value
            .parse()
            .map_err(|error| format!("invalid value for HTTP header `{name}`: {error}"))?;
        value.set_sensitive(true);
        resolved.insert(name, value);
    }
    if let Some(bearer) = bearer {
        let token = bearer.resolve()?;
        if token.trim().is_empty() {
            return Err("resolved bearer token must not be empty".to_owned());
        }
        let mut value: reqwest::header::HeaderValue = format!("Bearer {token}")
            .parse()
            .map_err(|error| format!("invalid bearer token value: {error}"))?;
        value.set_sensitive(true);
        resolved.insert(reqwest::header::AUTHORIZATION, value);
    }
    let session = McpClientSession::new(protocol_version, CLIENT_NAME, CLIENT_VERSION)
        .map_err(|error| error.to_string())?;
    let mut client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if let Some((hostname, addresses)) = resolved_endpoint {
        client = client.resolve_to_addrs(hostname, addresses);
    }
    let connection = HttpMcpConnection {
        // The registry validates the configured origin before reaching this
        // adapter. Following redirects here would let that origin bounce the
        // request to a private or link-local address after validation.
        client: client
            .build()
            .map_err(|error| format!("failed to build MCP HTTP client: {error}"))?,
        url: url.clone(),
        headers: resolved,
        session_id: std::sync::Mutex::new(None),
        session: tokio::sync::Mutex::new(session),
        tool_timeout: config.tool_timeout_duration(),
    };

    let entries = tokio::time::timeout(config.startup_timeout_duration(), async {
        let mut session = connection.session.lock().await;
        let request = session.initialize_request().map_err(stringify)?;
        let response = connection
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no initialize response".to_owned())?;
        session.accept_initialize(&response).map_err(stringify)?;
        let notification = session.initialized_notification().map_err(stringify)?;
        drop(connection.post(&notification, false).await?);
        let mut entries = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let request = session
                .tools_list_request(cursor.as_deref())
                .map_err(stringify)?;
            let response = connection
                .post(&request, true)
                .await?
                .ok_or_else(|| "the MCP server returned no tools/list response".to_owned())?;
            let page = session.accept_tools_list(&response).map_err(stringify)?;
            entries.extend(deferred_entries_for_page(config, server_name, &page));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok::<_, String>(entries)
    })
    .await
    .map_err(|_| {
        format!(
            "MCP startup for `{server_name}` exceeded {:.1} seconds",
            config.startup_timeout_duration().as_secs_f64()
        )
    })??;

    Ok((entries, Arc::new(connection)))
}

impl HttpMcpConnection {
    /// One JSON-RPC POST. `expect_response` distinguishes requests (a JSON
    /// body is required) from notifications (202/204/empty is success).
    async fn post(&self, message: &Value, expect_response: bool) -> Result<Option<Value>, String> {
        let mut request = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .json(message);
        let session_id = self
            .session_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(session_id) = session_id {
            request = request.header("mcp-session-id", session_id);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("MCP HTTP request failed: {error}"))?;
        if let Some(issued) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
        {
            *self
                .session_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(issued.to_owned());
        }
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if status == reqwest::StatusCode::ACCEPTED || status == reqwest::StatusCode::NO_CONTENT {
            return if expect_response {
                Err(format!("the MCP server returned {status} without a body"))
            } else {
                Ok(None)
            };
        }
        if !status.is_success() {
            return Err(format!("the MCP server returned HTTP {status}"));
        }
        let body = read_http_body_capped(response).await?;
        if body.is_empty() {
            return if expect_response {
                Err("the MCP server returned an empty body".to_owned())
            } else {
                Ok(None)
            };
        }
        if content_type.starts_with("text/event-stream") {
            return sse_json_rpc_response(&body, message.get("id"), expect_response);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|error| format!("MCP response body is not valid JSON: {error}"))
    }
}

/// Reads a finite HTTP response while limiting allocation as bytes arrive.
async fn read_http_body_capped(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("failed to read the MCP response body: {error}"))?
    {
        if body.len() + chunk.len() > MCP_MAX_RESULT_BYTES {
            return Err(format!(
                "MCP response body exceeds the {MCP_MAX_RESULT_BYTES}-byte bound"
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Extracts the JSON-RPC response carried by a finite SSE response. MCP POST
/// responses can interleave notifications with the response, so matching the
/// request id is mandatory rather than accepting the first `data:` event.
fn sse_json_rpc_response(
    body: &[u8],
    expected_id: Option<&Value>,
    expect_response: bool,
) -> Result<Option<Value>, String> {
    let text = std::str::from_utf8(body)
        .map_err(|error| format!("MCP SSE response is not valid UTF-8: {error}"))?;
    let mut data = String::new();
    let mut matched = None;

    let flush = |data: &mut String, matched: &mut Option<Value>| -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let event: Value = serde_json::from_str(data)
            .map_err(|error| format!("MCP SSE data event is not valid JSON: {error}"))?;
        if expected_id.is_some_and(|expected| event.get("id") == Some(expected)) {
            if matched.is_some() {
                return Err("MCP SSE response repeated the request id".to_owned());
            }
            *matched = Some(event);
        }
        data.clear();
        Ok(())
    };

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            flush(&mut data, &mut matched)?;
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    flush(&mut data, &mut matched)?;

    if expect_response {
        matched
            .map(Some)
            .ok_or_else(|| "MCP SSE stream ended without the matching JSON-RPC response".to_owned())
    } else {
        Ok(None)
    }
}

#[async_trait]
impl McpToolCaller for HttpMcpConnection {
    async fn call_tool(
        &self,
        remote_name: &str,
        arguments: Map<String, Value>,
    ) -> Result<McpToolCallResult, String> {
        tokio::time::timeout(self.tool_timeout, async {
            let mut session = self.session.lock().await;
            let request = session
                .tool_call_request(remote_name, arguments)
                .map_err(stringify)?;
            let response = self
                .post(&request, true)
                .await?
                .ok_or_else(|| "the MCP server returned no tools/call response".to_owned())?;
            session.accept_tool_call(&response).map_err(stringify)
        })
        .await
        .map_err(|_| {
            format!(
                "MCP tool {remote_name} exceeded {:.1} seconds",
                self.tool_timeout.as_secs_f64()
            )
        })?
    }
}

impl HttpMcpConnection {
    /// Lists one page of tools through the initialized HTTP session.
    pub async fn list_tools(&self, cursor: Option<&str>) -> Result<McpToolsPage, String> {
        let mut session = self.session.lock().await;
        let request = session.tools_list_request(cursor).map_err(stringify)?;
        let response = self
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no tools/list response".to_owned())?;
        session.accept_tools_list(&response).map_err(stringify)
    }

    /// Lists connector resources through the governed HTTP session.
    pub async fn list_resources(&self, cursor: Option<&str>) -> Result<McpResourcesPage, String> {
        let mut session = self.session.lock().await;
        let request = session.resources_list_request(cursor).map_err(stringify)?;
        let response = self
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no resources/list response".to_owned())?;
        session.accept_resources_list(&response).map_err(stringify)
    }

    /// Reads one connector resource URI through the governed HTTP session.
    pub async fn read_resource(&self, uri: &str) -> Result<McpResourceReadResult, String> {
        let mut session = self.session.lock().await;
        let request = session.resources_read_request(uri).map_err(stringify)?;
        let response = self
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no resources/read response".to_owned())?;
        session.accept_resources_read(&response).map_err(stringify)
    }

    /// Lists connector prompts through the governed HTTP session.
    pub async fn list_prompts(&self, cursor: Option<&str>) -> Result<McpPromptsPage, String> {
        let mut session = self.session.lock().await;
        let request = session.prompts_list_request(cursor).map_err(stringify)?;
        let response = self
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no prompts/list response".to_owned())?;
        session.accept_prompts_list(&response).map_err(stringify)
    }

    /// Expands one named connector prompt through the governed HTTP session.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<McpPromptGetResult, String> {
        let mut session = self.session.lock().await;
        let request = session
            .prompts_get_request(name, arguments)
            .map_err(stringify)?;
        let response = self
            .post(&request, true)
            .await?
            .ok_or_else(|| "the MCP server returned no prompts/get response".to_owned())?;
        session.accept_prompts_get(&response).map_err(stringify)
    }

    /// Responds to a server-originated elicitation request. The server may
    /// answer with 202/204 because this is a JSON-RPC response, not a request
    /// that expects another result envelope.
    pub async fn respond_to_elicitation(
        &self,
        request_id: u64,
        action: &str,
        content: Value,
    ) -> Result<(), String> {
        let response = McpClientSession::elicitation_response(request_id, action, content)
            .map_err(stringify)?;
        self.post(&response, false).await.map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Configuration and discovery bootstrap
// ---------------------------------------------------------------------------

/// Top-level MCP configuration: an explicit protocol version (never a baked
/// default) and the named servers.
pub struct McpRuntimeConfig {
    pub protocol_version: String,
    pub set: McpServerSet,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    protocol_version: String,
    servers: BTreeMap<String, RawServer>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, tag = "transport", rename_all = "snake_case")]
enum RawServer {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        enabled_tools: Option<Vec<String>>,
        #[serde(default)]
        disabled_tools: Vec<String>,
        #[serde(default)]
        startup_timeout_secs: Option<u64>,
        #[serde(default)]
        tool_timeout_secs: Option<u64>,
    },
    Http {
        url: String,
        /// Environment variable NAME holding the bearer token. There is
        /// deliberately no inline token field.
        #[serde(default)]
        bearer_token_env: Option<String>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        /// Header name → environment variable NAME for secret headers.
        #[serde(default)]
        header_envs: BTreeMap<String, String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        enabled_tools: Option<Vec<String>>,
        #[serde(default)]
        disabled_tools: Vec<String>,
        #[serde(default)]
        startup_timeout_secs: Option<u64>,
        #[serde(default)]
        tool_timeout_secs: Option<u64>,
    },
}

/// Parses and validates the MCP server configuration JSON.
///
/// # Errors
///
/// Serde or [`McpBuilder`] validation failures as messages.
pub fn parse_mcp_servers_config(json: &str) -> Result<McpRuntimeConfig, String> {
    let raw: RawConfig = serde_json::from_str(json)
        .map_err(|error| format!("invalid MCP server configuration: {error}"))?;
    if raw.protocol_version.trim().is_empty() {
        return Err("MCP protocol_version must not be empty".to_owned());
    }
    let mut builder = McpBuilder::default();
    for (name, server) in raw.servers {
        let configured = match server {
            RawServer::Stdio {
                command,
                args,
                env,
                cwd,
                description,
                enabled_tools,
                disabled_tools,
                startup_timeout_secs,
                tool_timeout_secs,
            } => {
                let mut config = McpServer::stdio(command).args(args);
                for (key, value) in env {
                    config = config.env(key, value);
                }
                if let Some(cwd) = cwd {
                    config = config.cwd(cwd);
                }
                apply_common(
                    config,
                    description,
                    enabled_tools,
                    disabled_tools,
                    startup_timeout_secs,
                    tool_timeout_secs,
                )
            }
            RawServer::Http {
                url,
                bearer_token_env,
                headers,
                header_envs,
                description,
                enabled_tools,
                disabled_tools,
                startup_timeout_secs,
                tool_timeout_secs,
            } => {
                let mut config = McpServer::http(url);
                if let Some(variable) = bearer_token_env {
                    config = config.bearer_token_env(variable);
                }
                for (header, value) in headers {
                    config = config.header(header, value);
                }
                for (header, variable) in header_envs {
                    config = config.header_env(header, variable);
                }
                apply_common(
                    config,
                    description,
                    enabled_tools,
                    disabled_tools,
                    startup_timeout_secs,
                    tool_timeout_secs,
                )
            }
        };
        builder = builder.server(name, configured);
    }
    let set = builder.build().map_err(|error| error.to_string())?;
    Ok(McpRuntimeConfig {
        protocol_version: raw.protocol_version,
        set,
    })
}

fn apply_common(
    mut config: McpServer,
    description: Option<String>,
    enabled_tools: Option<Vec<String>>,
    disabled_tools: Vec<String>,
    startup_timeout_secs: Option<u64>,
    tool_timeout_secs: Option<u64>,
) -> McpServer {
    if let Some(description) = description {
        config = config.description(description);
    }
    if let Some(enabled) = enabled_tools {
        config = config.enabled_tools(enabled);
    }
    if !disabled_tools.is_empty() {
        config = config.disabled_tools(disabled_tools);
    }
    if let Some(secs) = startup_timeout_secs {
        config = config.startup_timeout(Duration::from_secs(secs));
    }
    if let Some(secs) = tool_timeout_secs {
        config = config.tool_timeout(Duration::from_secs(secs));
    }
    config
}

/// Loads `HSM_MCP_SERVERS` (JSON) if set and non-empty.
///
/// # Errors
///
/// Parse/validation failures — a malformed configuration is an error, never
/// a silent empty set.
pub fn load_mcp_servers_from_env() -> Result<Option<McpRuntimeConfig>, String> {
    match std::env::var("HSM_MCP_SERVERS") {
        Ok(json) if !json.trim().is_empty() => parse_mcp_servers_config(&json).map(Some),
        _ => Ok(None),
    }
}

struct ConfiguredMcpStarter {
    protocol_version: String,
    servers: Vec<(String, McpServer)>,
}

impl ConfiguredMcpStarter {
    async fn discover(&self, discovery: &McpDiscovery, refresh: bool) {
        let attempts = self.servers.iter().map(|(name, server_config)| {
            let name = name.clone();
            let server_config = server_config.clone();
            let protocol_version = self.protocol_version.clone();
            async move {
                let connected = match server_config.transport() {
                    McpTransport::Stdio { command, args, .. } => {
                        match registered_stdio_artifact(command, args) {
                            Ok((_, digest)) => connect_registered_stdio(
                                &name,
                                &server_config,
                                &protocol_version,
                                &digest,
                            )
                            .await
                            .map(|(entries, connection)| {
                                (entries, connection as Arc<dyn McpToolCaller>)
                            }),
                            Err(error) => Err(error),
                        }
                    }
                    McpTransport::StreamableHttp { .. } => {
                        connect_http(&name, &server_config, &protocol_version)
                            .await
                            .map(|(entries, connection)| {
                                (entries, connection as Arc<dyn McpToolCaller>)
                            })
                    }
                };
                (name, connected)
            }
        });
        for (name, connected) in futures::future::join_all(attempts).await {
            match connected {
                Ok((entries, caller)) => {
                    if refresh {
                        if let Err(error) =
                            discovery.refresh_server_connected(&name, entries, caller)
                        {
                            tracing::warn!(server = %name, %error, "MCP schema refresh could not be applied");
                        }
                    } else {
                        discovery.complete_server_connected(&name, entries, caller);
                    }
                }
                Err(error) => {
                    if refresh {
                        if let Err(error) = discovery.refresh_server_failed(&name, error) {
                            tracing::warn!(server = %name, %error, "MCP schema refresh failure could not be applied");
                        }
                    } else {
                        discovery.complete_server_failed(&name, error);
                    }
                }
            }
        }
    }
}

#[async_trait]
impl McpDiscoveryStarter for ConfiguredMcpStarter {
    async fn start(&self, discovery: &McpDiscovery) {
        self.discover(discovery, false).await;
    }

    async fn refresh(&self, discovery: &McpDiscovery) {
        self.discover(discovery, true).await;
    }
}

/// Builds dormant shared discovery state for a configuration. The first
/// valid, admitted `tool_search` synchronously starts all configured servers
/// through the governed transports; concurrent first searches share that
/// single startup flight. Failures surface through the discovery state.
#[must_use]
pub fn spawn_discovery(config: &McpRuntimeConfig) -> Arc<McpDiscovery> {
    let starter = ConfiguredMcpStarter {
        protocol_version: config.protocol_version.clone(),
        servers: config
            .set
            .servers()
            .iter()
            .map(|server| (server.name.clone(), server.config.clone()))
            .collect(),
    };
    McpDiscovery::new_dormant(
        config.set.servers().len(),
        config.set.discovery_timeout(),
        Arc::new(starter),
    )
}

fn stringify(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use hsm_agent_tools::mcp_config::{McpBuilder, McpServer};
    use serde_json::{json, Map, Value};
    use std::net::SocketAddr;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const VERSION: &str = "2026-test-version";

    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp-stdio-server.mjs")
    }

    fn stdio_config() -> McpServer {
        McpServer::stdio("node")
            .arg(fixture_path().to_string_lossy())
            .startup_timeout(Duration::from_secs(20))
            .tool_timeout(Duration::from_secs(20))
    }

    #[test]
    fn registered_stdio_requires_content_bound_native_artifact() {
        let error = registered_stdio_artifact("npx", &["-y".into(), "example@1.0.0".into()])
            .expect_err("package strings do not attest downloaded code");
        assert!(error.contains("absolute native executable"), "{error}");

        if !cfg!(target_os = "macos") {
            let error = registered_stdio_artifact("/usr/bin/true", &[])
                .expect_err("unsupported platforms cannot register stdio");
            assert!(error.contains("unsupported"), "{error}");
            return;
        }

        let (path, first) = registered_stdio_artifact("/usr/bin/true", &[])
            .expect("system native executable is eligible");
        assert_eq!(path, PathBuf::from("/usr/bin/true"));
        let (_, changed_args) = registered_stdio_artifact("/usr/bin/true", &["--changed".into()])
            .expect("same executable with different arguments");
        assert_ne!(
            first, changed_args,
            "the trusted digest binds launch arguments"
        );
    }

    #[tokio::test]
    async fn registered_stdio_rejects_mismatched_digest_before_spawn() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let config = McpServer::stdio("/usr/bin/true");
        let error = match connect_registered_stdio(
            "fixture",
            &config,
            VERSION,
            &format!("sha256:{}", "0".repeat(64)),
        )
        .await
        {
            Ok(_) => panic!("mismatched artifact digest reached spawn"),
            Err(error) => error,
        };
        assert!(error.contains("changed since trust"), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn registered_stdio_sandbox_denies_unrelated_read_and_write() {
        let mut allowed =
            registered_stdio_command(Path::new("/usr/bin/printf"), &["sandbox-ok".into()])
                .expect("sandbox command");
        let output = allowed.output().await.expect("sandbox positive probe");
        assert!(
            output.status.success(),
            "sandbox positive probe: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"sandbox-ok");

        let mut readable_system = registered_stdio_command(
            Path::new("/bin/cat"),
            &["/System/Library/CoreServices/SystemVersion.plist".into()],
        )
        .expect("system read probe");
        let output = readable_system.output().await.expect("system read probe");
        assert!(
            output.status.success(),
            "native cat must run inside the sandbox"
        );

        let mut denied_read =
            registered_stdio_command(Path::new("/bin/cat"), &["/etc/passwd".into()])
                .expect("sandbox read probe");
        let output = denied_read.output().await.expect("sandbox read probe");
        assert!(
            !output.status.success(),
            "sandbox read of /etc/passwd unexpectedly succeeded"
        );
        assert!(output.stdout.is_empty(), "sandbox leaked /etc/passwd bytes");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Operation not permitted"));

        let scratch = tempfile::tempdir().expect("scratch");
        let target = scratch.path().join("forbidden");
        let mut denied_write = registered_stdio_command(
            Path::new("/usr/bin/touch"),
            &[target.to_string_lossy().into_owned()],
        )
        .expect("sandbox write probe");
        let output = denied_write.output().await.expect("sandbox write probe");
        assert!(
            !output.status.success(),
            "sandbox write unexpectedly succeeded"
        );
        assert!(!target.exists(), "sandbox wrote outside /dev/null");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Operation not permitted"));
    }

    #[tokio::test]
    async fn stdio_handshake_discovery_and_call_against_the_fixture() {
        let (entries, connection) = connect_stdio("fixture", &stdio_config(), VERSION)
            .await
            .expect("stdio connect");
        assert!(entries
            .iter()
            .any(|entry| entry.canonical_name == "mcp__fixture__echo"));

        let mut arguments = Map::new();
        arguments.insert("message".into(), Value::String("hello".into()));
        let result = connection.call_tool("echo", arguments).await.unwrap();
        assert!(!result.is_error);
        assert_eq!(result.text, "fixture:hello");

        let mut arguments = Map::new();
        arguments.insert("message".into(), Value::String("__fail__".into()));
        let result = connection.call_tool("echo", arguments).await.unwrap();
        assert!(result.is_error, "server-reported failure is surfaced");
    }

    #[tokio::test]
    async fn the_stdio_child_environment_is_cleared_except_configured_values() {
        // HOME is guaranteed in the parent environment and deliberately NOT
        // forwarded; FIXTURE_TOKEN is configured explicitly and must arrive.
        assert!(std::env::var("HOME").is_ok(), "test precondition");
        let config = stdio_config().env("FIXTURE_TOKEN", "configured-ok");
        let (_entries, connection) = connect_stdio("fixture", &config, VERSION)
            .await
            .expect("stdio connect");
        let mut arguments = Map::new();
        arguments.insert("names".into(), json!(["HOME", "FIXTURE_TOKEN"]));
        let result = connection.call_tool("env_probe", arguments).await.unwrap();
        let probe: Value = serde_json::from_str(&result.text).unwrap();
        assert_eq!(probe["FIXTURE_TOKEN"], "configured-ok");
        assert!(
            probe["HOME"].is_null(),
            "parent environment must not leak into the MCP child: {probe}"
        );
    }

    #[tokio::test]
    async fn a_stdio_line_over_the_bound_fails_closed() {
        let (_entries, connection) = connect_stdio("fixture", &stdio_config(), VERSION)
            .await
            .expect("stdio connect");
        let mut arguments = Map::new();
        arguments.insert("message".into(), Value::String("__huge__".into()));
        let error = connection.call_tool("echo", arguments).await.unwrap_err();
        assert!(
            error.contains("bound"),
            "oversized line must fail closed: {error}"
        );
    }

    #[tokio::test]
    async fn stdio_discovery_follows_cursor_pages() {
        let config = stdio_config().env("MCP_FIXTURE_PAGED", "1");
        let (entries, _connection) = connect_stdio("fixture", &config, VERSION)
            .await
            .expect("stdio connect");
        let names: Vec<&str> = entries
            .iter()
            .map(|entry| entry.canonical_name.as_str())
            .collect();
        assert!(names.contains(&"mcp__fixture__echo"));
        assert!(
            names.contains(&"mcp__fixture__env_probe"),
            "second page must be discovered: {names:?}"
        );
    }

    // ------------------------------------------------------------------
    // Streamable HTTP subset
    // ------------------------------------------------------------------

    #[derive(Default)]
    struct HttpFixtureState {
        methods: Vec<String>,
        authorizations: Vec<String>,
        tenants: Vec<String>,
        session_ids: Vec<Option<String>>,
    }

    async fn http_fixture(
        state: Arc<Mutex<HttpFixtureState>>,
        sse_mode: bool,
    ) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        use axum::extract::State;
        use axum::http::HeaderMap;
        use axum::response::IntoResponse;
        use axum::routing::post;

        async fn handler(
            State((state, sse_mode)): State<(Arc<Mutex<HttpFixtureState>>, bool)>,
            headers: HeaderMap,
            body: String,
        ) -> axum::response::Response {
            let request: Value = serde_json::from_str(&body).unwrap();
            let method = request["method"].as_str().unwrap_or_default().to_owned();
            {
                let mut state = state.lock().unwrap();
                state.methods.push(method.clone());
                state.authorizations.push(
                    headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_owned(),
                );
                state.tenants.push(
                    headers
                        .get("x-tenant")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_owned(),
                );
                state.session_ids.push(
                    headers
                        .get("mcp-session-id")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned),
                );
            }
            if method != "initialize"
                && headers
                    .get("mcp-session-id")
                    .and_then(|value| value.to_str().ok())
                    != Some("session-abc")
            {
                return (
                    axum::http::StatusCode::BAD_REQUEST,
                    "missing MCP session id",
                )
                    .into_response();
            }
            if method == "notifications/initialized" {
                return axum::http::StatusCode::ACCEPTED.into_response();
            }
            let id = request["id"].clone();
            let result = match method.as_str() {
                "initialize" => json!({
                    "protocolVersion": request["params"]["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "http-fixture", "version": "0.1.0" },
                }),
                "tools/list" => json!({
                    "tools": [{
                        "name": "echo",
                        "description": "Echo over HTTP.",
                        "inputSchema": { "type": "object" },
                    }],
                }),
                "tools/call" => json!({
                    "content": [{
                        "type": "text",
                        "text": format!(
                            "http:{}",
                            request["params"]["arguments"]["message"].as_str().unwrap_or("")
                        ),
                    }],
                    "isError": false,
                }),
                other => panic!("unexpected method {other}"),
            };
            let envelope = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            if sse_mode {
                return (
                    [
                        ("content-type", "text/event-stream"),
                        ("mcp-session-id", "session-abc"),
                    ],
                    format!(
                        ": executor keepalive\n\nevent: message\ndata: {}\n\n",
                        envelope
                    ),
                )
                    .into_response();
            }
            (
                [
                    ("content-type", "application/json"),
                    ("mcp-session-id", "session-abc"),
                ],
                envelope.to_string(),
            )
                .into_response()
        }

        let app = axum::Router::new()
            .route("/mcp", post(handler))
            .with_state((state, sse_mode));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (address, server)
    }

    #[tokio::test]
    async fn configured_discovery_stays_dormant_then_concurrent_search_starts_once() {
        let state = Arc::new(Mutex::new(HttpFixtureState::default()));
        let (address, _server) = http_fixture(Arc::clone(&state), false).await;
        let set = McpBuilder::default()
            .server(
                "httpfix",
                McpServer::http(format!("http://{address}/mcp"))
                    .startup_timeout(Duration::from_secs(1)),
            )
            .build()
            .expect("configuration");
        let config = McpRuntimeConfig {
            protocol_version: VERSION.to_owned(),
            set,
        };

        let discovery = spawn_discovery(&config);
        assert!(discovery.available_definitions().is_empty());
        assert_eq!(discovery.pending_servers(), 1);

        let observed_start = tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if !state.lock().unwrap().methods.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            observed_start.is_err(),
            "construction and catalog inspection must not touch the MCP server"
        );

        let (first, second) = tokio::join!(
            discovery.search("echo", None),
            discovery.search("echo", None)
        );
        assert_eq!(first.unwrap().pending_servers, 0);
        assert_eq!(second.unwrap().pending_servers, 0);
        assert_eq!(
            state.lock().unwrap().methods,
            ["initialize", "notifications/initialized", "tools/list"],
            "concurrent first searches must share one governed HTTP startup"
        );
    }

    #[tokio::test]
    async fn http_handshake_call_binds_bearer_headers_and_session() {
        let state = Arc::new(Mutex::new(HttpFixtureState::default()));
        let (address, _server) = http_fixture(Arc::clone(&state), false).await;
        let config = McpServer::http(format!("http://{address}/mcp"))
            .bearer_token("secret-bearer")
            .header("x-tenant", "acme")
            .startup_timeout(Duration::from_secs(10))
            .tool_timeout(Duration::from_secs(10));
        let (entries, connection) = connect_http("httpfix", &config, VERSION)
            .await
            .expect("http connect");
        assert!(entries
            .iter()
            .any(|entry| entry.canonical_name == "mcp__httpfix__echo"));

        let mut arguments = Map::new();
        arguments.insert("message".into(), Value::String("hi".into()));
        let result = connection.call_tool("echo", arguments).await.unwrap();
        assert!(!result.is_error);
        assert_eq!(result.text, "http:hi");

        let state = state.lock().unwrap();
        assert!(state
            .authorizations
            .iter()
            .all(|value| value == "Bearer secret-bearer"));
        assert!(state.tenants.iter().all(|value| value == "acme"));
        // The first request has no session; every later request must echo the
        // server-issued session id.
        assert_eq!(state.session_ids[0], None);
        assert!(state.session_ids[1..]
            .iter()
            .all(|value| value.as_deref() == Some("session-abc")));
    }

    #[tokio::test]
    async fn http_transport_never_follows_redirects() {
        let destination_state = Arc::new(Mutex::new(HttpFixtureState::default()));
        let (destination, _destination_server) =
            http_fixture(Arc::clone(&destination_state), false).await;
        let destination_url = format!("http://{destination}/mcp");
        let redirector = axum::Router::new().route(
            "/mcp",
            post(move || {
                let destination_url = destination_url.clone();
                async move { axum::response::Redirect::temporary(&destination_url) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redirect_address = listener.local_addr().unwrap();
        let _redirect_server = tokio::spawn(async move {
            axum::serve(listener, redirector).await.unwrap();
        });

        let config = McpServer::http(format!("http://{redirect_address}/mcp"))
            .startup_timeout(Duration::from_secs(2));
        let error = connect_http("redirect", &config, VERSION)
            .await
            .err()
            .expect("redirect must be a terminal response");
        assert!(
            error.contains("307"),
            "redirect is surfaced, not followed: {error}"
        );
        assert!(
            destination_state.lock().unwrap().methods.is_empty(),
            "the redirect destination must never receive MCP traffic"
        );
    }

    #[tokio::test]
    async fn executor_style_sse_handshake_discovery_and_call_share_the_session() {
        let state = Arc::new(Mutex::new(HttpFixtureState::default()));
        let (address, _server) = http_fixture(Arc::clone(&state), true).await;
        let config = McpServer::http(format!("http://{address}/mcp"))
            .startup_timeout(Duration::from_secs(10))
            .tool_timeout(Duration::from_secs(10));
        let (entries, connection) = connect_http("httpfix", &config, VERSION)
            .await
            .expect("SSE handshake");
        assert_eq!(entries.len(), 1);

        let mut arguments = Map::new();
        arguments.insert("message".into(), Value::String("from-sse".into()));
        let result = connection.call_tool("echo", arguments).await.unwrap();
        assert_eq!(result.text, "http:from-sse");

        let state = state.lock().unwrap();
        assert_eq!(
            state.methods,
            [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call"
            ]
        );
        assert_eq!(state.session_ids[0], None);
        assert!(state.session_ids[1..]
            .iter()
            .all(|value| value.as_deref() == Some("session-abc")));
    }

    // ------------------------------------------------------------------
    // Configuration loading
    // ------------------------------------------------------------------

    #[test]
    fn parses_a_stdio_and_http_server_configuration() {
        let config = parse_mcp_servers_config(
            r#"{
                "protocol_version": "2026-test-version",
                "servers": {
                    "local": {
                        "transport": "stdio",
                        "command": "node",
                        "args": ["server.mjs"],
                        "env": { "MODE": "test" },
                        "description": "Local fixture.",
                        "disabled_tools": ["rm"]
                    },
                    "docs": {
                        "transport": "http",
                        "url": "https://example.test/mcp",
                        "bearer_token_env": "DOCS_TOKEN",
                        "headers": { "x-tenant": "acme" },
                        "tool_timeout_secs": 60
                    }
                }
            }"#,
        )
        .unwrap();
        assert_eq!(config.protocol_version, "2026-test-version");
        let names: Vec<&str> = config
            .set
            .servers()
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(names, ["docs", "local"]);
    }

    #[test]
    fn configuration_rejects_unknown_fields_and_inline_bearer_tokens() {
        // Unknown fields fail closed.
        assert!(parse_mcp_servers_config(
            r#"{"protocol_version":"v","servers":{"a":{"transport":"stdio","command":"node","surprise":true}}}"#,
        )
        .is_err());
        // There is deliberately no inline bearer_token field: a raw secret in
        // configuration would be visible to every config reader.
        assert!(parse_mcp_servers_config(
            r#"{"protocol_version":"v","servers":{"a":{"transport":"http","url":"https://x/mcp","bearer_token":"raw-secret"}}}"#,
        )
        .is_err());
        // The protocol version is explicit configuration, never a default.
        assert!(parse_mcp_servers_config(r#"{"servers":{}}"#).is_err());
        // Builder validation still applies (empty set).
        assert!(parse_mcp_servers_config(r#"{"protocol_version":"v","servers":{}}"#).is_err());
    }

    #[test]
    fn builder_validation_is_reachable_from_configuration() {
        let error = parse_mcp_servers_config(
            r#"{"protocol_version":"v","servers":{"a":{"transport":"stdio","command":"  "}}}"#,
        )
        .err()
        .unwrap();
        assert!(error.contains("empty"), "{error}");
        drop(McpBuilder::default());
    }
}

#[cfg(test)]
mod real_server_interop {
    use super::*;
    use hsm_agent_tools::mcp_config::McpServer;
    use serde_json::{Map, Value};
    use std::time::Duration;

    /// Installed real-world interop evidence for bead
    /// `hsm-nanocodex-mcp-tool-search-ls8`: the governed stdio transport
    /// against the official `@modelcontextprotocol/server-sequential-thinking`
    /// reference server (side-effect-free tool), launched through npx from
    /// the local cache. The pinned protocol version `2024-11-05` is what the
    /// installed server empirically echoes — the explicit-version posture
    /// means this pin is recorded evidence, not a baked default.
    #[tokio::test]
    #[ignore = "requires the npx-cached official reference MCP server; run with --ignored"]
    async fn official_reference_server_handshake_discovery_and_call() {
        let config = McpServer::stdio("npx")
            .args(["-y", "@modelcontextprotocol/server-sequential-thinking"])
            .startup_timeout(Duration::from_secs(60))
            .tool_timeout(Duration::from_secs(30));
        let (entries, connection) = connect_stdio("seq", &config, "2024-11-05")
            .await
            .expect("real-server stdio connect");
        assert!(
            entries
                .iter()
                .any(|entry| entry.canonical_name == "mcp__seq__sequentialthinking"),
            "discovered: {:?}",
            entries
                .iter()
                .map(|entry| entry.canonical_name.as_str())
                .collect::<Vec<_>>()
        );

        let mut arguments = Map::new();
        arguments.insert("thought".into(), Value::String("interop probe".into()));
        arguments.insert("nextThoughtNeeded".into(), Value::Bool(false));
        arguments.insert("thoughtNumber".into(), Value::from(1));
        arguments.insert("totalThoughts".into(), Value::from(1));
        let result = connection
            .call_tool("sequentialthinking", arguments)
            .await
            .expect("real-server tool call");
        assert!(!result.is_error, "{}", result.text);
        assert!(!result.content.is_empty());
    }
}
