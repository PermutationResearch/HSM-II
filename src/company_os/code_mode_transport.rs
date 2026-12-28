//! HTTP transport from [`CodeModeDriver`] to the governed executor code-mode
//! host (bead `hsm-nanocodex-governed-code-mode-b5l`, transport-bridge arc).
//!
//! This is the seam that makes governed code mode real end to end:
//!
//! ```text
//! CodeModeDriver (policy + ToolRegistry)   <- this transport ->   services/executor
//!                                                                   CodeModeHost
//!                                                                     node cell (sandboxed)
//! ```
//!
//! The monolith NEVER spawns the JavaScript host itself — the adoption plan
//! forbids a raw-`node` host outside the executor sandbox (§2), so the host is
//! owned by the executor and reached over its control-authorized HTTP session
//! API. The wire format on both sides is the unchanged NDJSON protocol; this
//! type only moves one line per request:
//!
//! | trait method   | route                                        |
//! |----------------|----------------------------------------------|
//! | (construction) | `POST /code-mode/session`                    |
//! | `send_line`    | `POST /code-mode/session/{id}/send`          |
//! | `recv_line`    | `GET  /code-mode/session/{id}/next?wait_ms=` |
//! | `terminate`    | `DELETE /code-mode/session/{id}`             |
//!
//! `next` long-polls and may answer `pending` when the cell is simply quiet;
//! that is NOT end-of-stream, so `recv_line` keeps polling and lets the
//! driver's own yield deadline decide when to park the cell. A `409` means the
//! executor already tore the session down after a protocol failure (8 MiB cap,
//! host death) — surfaced as an error so the driver fails the cell closed
//! instead of hanging.

use std::time::Duration;

use serde::Deserialize;

use super::code_mode_driver::CodeModeHostTransport;

/// How long each `next` request waits server-side before answering `pending`.
const NEXT_WAIT_MS: u64 = 5_000;

/// Per-request bound so a stalled or unresponsive executor cannot hang
/// `exec`, nested tool-result delivery, `wait(terminate)`, or `fail_host`
/// indefinitely. Comfortably above `NEXT_WAIT_MS` so a normal long-poll
/// `pending` answer is never mistaken for a stalled connection.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Bound on establishing the TCP connection itself, separate from the
/// overall request bound above.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

fn executor_base_url() -> String {
    std::env::var("HSM_EXECUTOR_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn executor_control_token() -> Option<String> {
    std::env::var("HSM_EXECUTOR_CONTROL_TOKEN")
        .ok()
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeModeSandboxAttestation {
    pub mechanism: String,
    pub profile: String,
    pub enforced: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedSession {
    session_id: String,
    sandbox: CodeModeSandboxAttestation,
    evidence_boundary: String,
}

impl CreatedSession {
    fn has_required_attestation(&self) -> bool {
        self.sandbox.enforced
            && matches!(
                self.sandbox.mechanism.as_str(),
                "seatbelt" | "landlock-seccomp"
            )
            && self.sandbox.profile == "code-mode"
            && self.evidence_boundary == "per_cell"
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FinishedCodeModeEvidence {
    pub execution_id: String,
    pub status: String,
    pub tool_result_count: usize,
}

#[derive(Debug, Deserialize)]
struct NextFrame {
    #[serde(default)]
    line: Option<serde_json::Value>,
    #[serde(default)]
    eof: bool,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    evidence: Option<FinishedCodeModeEvidence>,
}

async fn request_next_frame(
    client: reqwest::Client,
    url: String,
    control_token: Option<String>,
) -> Result<NextFrame, String> {
    let mut request = client.get(url);
    if let Some(token) = control_token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("code-mode receive failed: {error}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("code-mode receive rejected ({status}): {body}"));
    }
    response
        .json()
        .await
        .map_err(|error| format!("code-mode frame is invalid: {error}"))
}

#[derive(Debug, Deserialize)]
struct TerminationReply {
    terminated: bool,
}

fn validate_terminal_evidence(
    session_id: &str,
    active_cell: Option<u64>,
    observed_tool_results: usize,
    line: &serde_json::Value,
    evidence: Option<FinishedCodeModeEvidence>,
) -> Result<FinishedCodeModeEvidence, String> {
    let cell_id = line
        .get("cell_id")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "terminal code-mode frame lacks a numeric cell id".to_owned())?;
    if active_cell != Some(cell_id) {
        return Err("terminal code-mode frame does not match the active cell".to_owned());
    }
    let evidence = evidence
        .ok_or_else(|| "terminal code-mode frame lacks mandatory finished evidence".to_owned())?;
    let expected_id = format!("code-mode:{session_id}:{cell_id}");
    if evidence.execution_id != expected_id
        || evidence.status != "finished"
        || evidence.tool_result_count != observed_tool_results
    {
        return Err(format!(
            "terminal code-mode evidence mismatch: expected id={expected_id}, status=finished, tool_results={observed_tool_results}"
        ));
    }
    Ok(evidence)
}

/// A live code-mode session on the executor.
pub struct HttpCodeModeTransport {
    client: reqwest::Client,
    base: String,
    session_id: String,
    control_token: Option<String>,
    sandbox: CodeModeSandboxAttestation,
    evidence_boundary: String,
    last_evidence: Option<FinishedCodeModeEvidence>,
    active_cell: Option<u64>,
    observed_tool_results: usize,
    // Keep an in-flight long-poll alive when the driver's yield deadline
    // cancels `recv_line`. The next `wait` joins the same request and receives
    // its frame instead of issuing a competing read or losing the result.
    pending_read: Option<tokio::task::JoinHandle<Result<NextFrame, String>>>,
}

impl HttpCodeModeTransport {
    /// Opens a session, spawning a sandboxed host for `workspace_root`.
    ///
    /// # Errors
    ///
    /// When the executor is unreachable, refuses the control token, or cannot
    /// spawn the host.
    pub async fn open(workspace_root: &str) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| format!("failed to build code-mode HTTP client: {error}"))?;
        let base = executor_base_url();
        let control_token = executor_control_token();
        let mut request = client
            .post(format!("{base}/code-mode/session"))
            .json(&serde_json::json!({ "workspaceRoot": workspace_root }));
        if let Some(token) = &control_token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("executor code-mode session request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!(
                "executor refused a code-mode session ({status}): {body}"
            ));
        }
        let created: CreatedSession = response
            .json()
            .await
            .map_err(|error| format!("executor code-mode session reply is invalid: {error}"))?;
        if !created.has_required_attestation() {
            return Err(format!(
                "executor code-mode session lacks required sandbox/evidence attestation: {:?}, boundary={}",
                created.sandbox, created.evidence_boundary
            ));
        }
        Ok(Self {
            client,
            base,
            session_id: created.session_id,
            control_token,
            sandbox: created.sandbox,
            evidence_boundary: created.evidence_boundary,
            last_evidence: None,
            active_cell: None,
            observed_tool_results: 0,
            pending_read: None,
        })
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    #[must_use]
    pub fn sandbox_attestation(&self) -> &CodeModeSandboxAttestation {
        &self.sandbox
    }

    #[must_use]
    pub fn evidence_boundary(&self) -> &str {
        &self.evidence_boundary
    }

    #[must_use]
    pub fn last_evidence(&self) -> Option<&FinishedCodeModeEvidence> {
        self.last_evidence.as_ref()
    }

    fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.control_token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }
}

#[async_trait::async_trait]
impl CodeModeHostTransport for HttpCodeModeTransport {
    async fn send_line(&mut self, line: Vec<u8>) -> Result<(), String> {
        // The driver hands us an encoded NDJSON line; the route takes the
        // message as a JSON body, so strip the trailing newline and re-parse.
        let trimmed = line.strip_suffix(b"\n").unwrap_or(&line);
        let message: serde_json::Value = serde_json::from_slice(trimmed)
            .map_err(|error| format!("outbound code-mode line is not JSON: {error}"))?;
        let message_type = message
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let outbound_cell_id = message.get("cell_id").and_then(serde_json::Value::as_u64);
        // Validate before the POST: once the request is sent, a malformed or
        // mismatched line has already been delivered to the executor and a
        // local `Err` afterwards cannot undo that delivery.
        match message_type.as_deref() {
            Some("execute") if outbound_cell_id.is_none() => {
                return Err("outbound execute is missing a numeric cell id".to_owned());
            }
            Some("tool_result") if outbound_cell_id != self.active_cell => {
                return Err("outbound tool result does not match the active cell".to_owned());
            }
            _ => {}
        }
        let response = self
            .authorized(
                self.client
                    .post(format!(
                        "{}/code-mode/session/{}/send",
                        self.base, self.session_id
                    ))
                    .json(&message),
            )
            .send()
            .await
            .map_err(|error| format!("code-mode send failed: {error}"))?;
        if response.status().is_success() {
            match message_type.as_deref() {
                Some("execute") => {
                    self.active_cell = outbound_cell_id;
                    self.observed_tool_results = 0;
                    self.last_evidence = None;
                }
                Some("tool_result") => {
                    self.observed_tool_results = self.observed_tool_results.saturating_add(1);
                }
                _ => {}
            }
            Ok(())
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            Err(format!("code-mode send rejected ({status}): {body}"))
        }
    }

    async fn recv_line(&mut self) -> Result<Option<Vec<u8>>, String> {
        loop {
            if self.pending_read.is_none() {
                let client = self.client.clone();
                let url = format!(
                    "{}/code-mode/session/{}/next?wait_ms={NEXT_WAIT_MS}",
                    self.base, self.session_id
                );
                let control_token = self.control_token.clone();
                self.pending_read = Some(tokio::spawn(async move {
                    request_next_frame(client, url, control_token).await
                }));
            }
            let frame_result = {
                let pending_read = self
                    .pending_read
                    .as_mut()
                    .expect("pending read was created");
                pending_read.await
            };
            self.pending_read = None;
            let frame = frame_result
                .map_err(|error| format!("code-mode receive task failed: {error}"))??;
            if frame.eof {
                return Ok(None);
            }
            if let Some(line) = frame.line {
                let terminal = matches!(
                    line.get("type").and_then(serde_json::Value::as_str),
                    Some("done" | "error")
                );
                if terminal {
                    let evidence = validate_terminal_evidence(
                        &self.session_id,
                        self.active_cell,
                        self.observed_tool_results,
                        &line,
                        frame.evidence,
                    )?;
                    self.last_evidence = Some(evidence);
                    self.active_cell = None;
                } else if frame.evidence.is_some() {
                    return Err("non-terminal code-mode frame carried terminal evidence".to_owned());
                }
                return serde_json::to_vec(&line)
                    .map(Some)
                    .map_err(|error| format!("code-mode frame cannot be re-encoded: {error}"));
            }
            // `pending` only means the cell is quiet — keep waiting and let the
            // driver's yield deadline decide when to park it. A frame that is
            // none of line/eof/pending (e.g. `{}`) is malformed: report it
            // instead of assuming `pending` (which panics in debug builds and
            // silently spins forever in release).
            if !frame.pending {
                return Err("code-mode frame is neither a line, eof, nor pending".to_owned());
            }
        }
    }

    async fn terminate(&mut self) -> Result<(), String> {
        let response = self
            .authorized(self.client.delete(format!(
                "{}/code-mode/session/{}",
                self.base, self.session_id
            )))
            .send()
            .await
            .map_err(|error| format!("code-mode termination request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("code-mode termination rejected ({status}): {body}"));
        }
        let reply: TerminationReply = response
            .json()
            .await
            .map_err(|error| format!("code-mode termination reply is invalid: {error}"))?;
        if !reply.terminated {
            return Err("code-mode termination was not confirmed by the executor".to_owned());
        }
        self.active_cell = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use hsm_agent_tools::{Tool, ToolContext, ToolDefinition, ToolExecution, ToolInput, Tools};
    use serde_json::{json, Value};

    use super::*;
    use crate::company_os::code_mode_driver::{CodeModeDriver, DispatchReceipt, DispatchReceipts};

    #[test]
    fn base_url_falls_back_to_the_local_executor() {
        // Only asserts the shape of the default; env-dependent values are the
        // embedder's to configure.
        let base = executor_base_url();
        assert!(
            base.starts_with("http"),
            "base url must be absolute: {base}"
        );
        assert!(!base.ends_with('/'), "trailing slash must be trimmed");
    }

    #[test]
    fn next_frame_variants_decode() {
        let pending: NextFrame = serde_json::from_str(r#"{"pending":true}"#).unwrap();
        assert!(pending.pending && !pending.eof && pending.line.is_none());
        let eof: NextFrame = serde_json::from_str(r#"{"eof":true}"#).unwrap();
        assert!(eof.eof);
        let line: NextFrame =
            serde_json::from_str(r#"{"line":{"type":"done","cell_id":1}}"#).unwrap();
        assert_eq!(line.line.unwrap()["type"], "done");
        let evidenced: NextFrame = serde_json::from_str(
            r#"{"line":{"type":"done","cell_id":1},"evidence":{"executionId":"code-mode:s:1","status":"finished","toolResultCount":0}}"#,
        )
        .unwrap();
        assert_eq!(evidenced.evidence.unwrap().status, "finished");
    }

    #[test]
    fn created_session_requires_the_executor_kernel_and_evidence_contract() {
        let mut created: CreatedSession = serde_json::from_str(
            r#"{"sessionId":"abc","sandbox":{"mechanism":"seatbelt","profile":"code-mode","enforced":true},"evidenceBoundary":"per_cell"}"#,
        )
        .unwrap();
        assert_eq!(created.session_id, "abc");
        assert!(created.sandbox.enforced);
        assert_eq!(created.evidence_boundary, "per_cell");
        assert!(created.has_required_attestation());
        for mechanism in ["none", "landlock"] {
            created.sandbox.mechanism = mechanism.into();
            assert!(!created.has_required_attestation());
        }
        created.sandbox.mechanism = "landlock-seccomp".into();
        assert!(created.has_required_attestation());
        created.sandbox.enforced = false;
        assert!(!created.has_required_attestation());
        created.sandbox.enforced = true;
        created.sandbox.profile = "workspace".into();
        assert!(!created.has_required_attestation());
        created.sandbox.profile = "code-mode".into();
        created.evidence_boundary = "session".into();
        assert!(!created.has_required_attestation());
    }

    #[test]
    fn terminal_frame_requires_matching_finished_evidence() {
        let line = json!({"type": "done", "cell_id": 7});
        let missing = validate_terminal_evidence("s", Some(7), 1, &line, None).unwrap_err();
        assert!(missing.contains("lacks mandatory finished evidence"));

        for evidence in [
            FinishedCodeModeEvidence {
                execution_id: "code-mode:s:8".to_owned(),
                status: "finished".to_owned(),
                tool_result_count: 1,
            },
            FinishedCodeModeEvidence {
                execution_id: "code-mode:s:7".to_owned(),
                status: "aborted".to_owned(),
                tool_result_count: 1,
            },
            FinishedCodeModeEvidence {
                execution_id: "code-mode:s:7".to_owned(),
                status: "finished".to_owned(),
                tool_result_count: 2,
            },
        ] {
            let error =
                validate_terminal_evidence("s", Some(7), 1, &line, Some(evidence)).unwrap_err();
            assert!(error.contains("evidence mismatch"));
        }

        let valid = FinishedCodeModeEvidence {
            execution_id: "code-mode:s:7".to_owned(),
            status: "finished".to_owned(),
            tool_result_count: 1,
        };
        assert_eq!(
            validate_terminal_evidence("s", Some(7), 1, &line, Some(valid.clone())).unwrap(),
            valid
        );
    }

    struct LiveReadTool(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl Tool for LiveReadTool {
        fn name(&self) -> &str {
            "read"
        }

        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function("read", "Live code-mode probe", json!({"type":"object"}))
        }

        async fn execute(&self, _input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
            self.0.fetch_add(1, Ordering::SeqCst);
            ToolExecution::text(r#"{"bytes":42}"#)
        }
    }

    #[derive(Default)]
    struct LiveReceipts(Mutex<Vec<DispatchReceipt>>);

    #[async_trait::async_trait]
    impl DispatchReceipts for LiveReceipts {
        async fn record(&self, receipt: DispatchReceipt) -> Result<(), String> {
            self.0.lock().expect("receipt lock").push(receipt);
            Ok(())
        }
    }

    /// Real Rust driver -> control-authorized executor -> mandatory kernel
    /// sandbox -> nested governed tool -> per-cell evidence boundary.
    #[tokio::test]
    #[ignore = "requires HSM_CODE_MODE_LIVE_E2E=1 and a running executor"]
    async fn live_executor_nested_tool_round_trip_is_sandboxed_and_evidenced() {
        assert_eq!(
            std::env::var("HSM_CODE_MODE_LIVE_E2E").as_deref(),
            Ok("1"),
            "live probe must be explicitly enabled"
        );
        let counter = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(LiveReceipts::default());
        let tools = Arc::new(
            Tools::builder()
                .tool(LiveReadTool(Arc::clone(&counter)))
                .build()
                .expect("live tool registry"),
        );
        let env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let transport = HttpCodeModeTransport::open(
            std::env::current_dir()
                .expect("current directory")
                .to_str()
                .expect("utf-8 workspace"),
        )
        .await
        .expect("open live executor session");
        drop(env_lock);
        assert!(transport.sandbox_attestation().enforced);
        let expected = match std::env::consts::OS {
            "macos" => "seatbelt",
            "linux" => "landlock-seccomp",
            os => panic!("unsupported code-mode sandbox platform: {os}"),
        };
        assert_eq!(transport.sandbox_attestation().mechanism, expected);
        assert_eq!(transport.sandbox_attestation().profile, "code-mode");
        assert_eq!(transport.evidence_boundary(), "per_cell");

        let session_id = transport.session_id().to_owned();
        let mut driver = CodeModeDriver::new(
            transport,
            |_name: &str, _input: &Value| Ok(()),
            tools,
            crate::company_os::mcp_discovery::McpDiscovery::new(
                0,
                std::time::Duration::from_secs(1),
            ),
            session_id,
            receipts.clone(),
        );
        let outcome = driver
            .exec(r#"const r = await tools.read({path: "probe"}); text(r.bytes);"#)
            .await;
        assert!(outcome.success, "{}", outcome.output);
        assert_eq!(outcome.nested_calls, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(receipts.0.lock().expect("receipt lock").len(), 2);
        let evidence = driver
            .transport()
            .last_evidence()
            .expect("executor returned finished cell evidence");
        assert_eq!(evidence.status, "finished");
        assert_eq!(evidence.tool_result_count, 1);
    }
}
