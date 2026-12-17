//! Governed code-mode driver: wires the Phase 5 protocol core and the Phase 6
//! deferred-tool catalog into the agent loop (beads
//! `hsm-nanocodex-governed-code-mode-b5l` + `hsm-nanocodex-mcp-tool-search-ls8`).
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! The observe/yield/wait/terminate semantics are derived from nanocodex
//! `crates/nanocodex-tools/src/code_mode/mod.rs` (`observe_cell`,
//! `CodeModeRuntime::{execute,wait}`), pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - **The host is a SEAM, never a spawned process.** Upstream's cell actor
//!   spawns and owns a raw `node` child. Here [`CodeModeHostTransport`] is an
//!   injected transport; the production implementation is the governed
//!   executor sandbox host (`services/executor`, a later arc of `b5l`). This
//!   module contains no `Command::new` and no fallback host.
//! - **Every nested call is authorization-gated.** Upstream dispatches
//!   nested `tool_call`s straight into its registry. Here each dispatch goes
//!   through the Phase 5 [`NestedCallPolicy`]; a denial is answered with
//!   [`refusal_result_message`] and nothing executes.
//! - **Deferred MCP contract enforced in the dispatch path.** `tool_search`
//!   is served from the Phase 6 [`DeferredCatalog`] (search activates); an
//!   `mcp__`-prefixed call is refused unless a search activated it, and an
//!   activated tool whose remote transport is not yet wired fails closed
//!   with an explicit error instead of pretending to run (MCP transports are
//!   the `ls8` transports arc).
//! - **Single live cell.** Upstream parks multiple concurrent cells behind a
//!   shared-host mutex; this driver serializes at the API instead: `exec`
//!   refuses while a cell is parked. Nested calls are serviced only during
//!   an `exec`/`wait` observation window (a parked cell's calls wait for the
//!   next `wait`), and they are dispatched sequentially, not concurrently.
//! - Content items are opaque `serde_json::Value`s rendered as text/compact
//!   JSON; the rich content model arrives with the phase that needs it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use hsm_agent_tools::code_mode::{
    encode_protocol_line, parse_exec_source, refusal_result_message, CellAction, CellSession,
    ExecuteMessage, NestedCallPolicy, RuntimeEvent, ToolResultMessage, WaitArguments,
};
use hsm_agent_tools::tool_search::{SearchInput, TOOL_SEARCH_NAME};

use super::mcp_discovery::McpDiscovery;
use hsm_agent_tools::{ToolContext, ToolDefinition, ToolInput, Tools};
use serde_json::Value;
use std::sync::Arc;

/// Upstream `INITIAL_YIELD` (non-test) and `DEFAULT_WAIT_YIELD`.
const INITIAL_YIELD: Duration = Duration::from_secs(10);
const DEFAULT_WAIT_YIELD: Duration = Duration::from_secs(10);
const MAX_OBSERVATION_YIELD: Duration = Duration::from_secs(60);
const MAX_CELL_NESTED_CALLS: usize = 256;
const MAX_NOTIFICATIONS_PER_OBSERVATION: usize = 256;
const MAX_NOTIFICATION_BYTES_PER_OBSERVATION: usize = 1024 * 1024;
/// Cell output budget applied before anything reaches the model.
const OUTPUT_TOKEN_BUDGET: usize = hsm_agent_tools::code_mode::DEFAULT_MAX_OUTPUT_TOKENS;

/// Transport to the governed code-mode host. The production implementation is
/// the sandboxed executor service; tests use a scripted fake. The driver
/// never spawns the host itself.
#[async_trait::async_trait]
pub trait CodeModeHostTransport: Send {
    /// Sends one encoded protocol line (newline included) to the host.
    async fn send_line(&mut self, line: Vec<u8>) -> Result<(), String>;
    /// Receives the next protocol line's content (newline stripped), or
    /// `None` at end of stream.
    async fn recv_line(&mut self) -> Result<Option<Vec<u8>>, String>;
    /// Hard-terminates the host (upstream kills the child process). The
    /// governed host maps this to sandbox teardown.
    async fn terminate(&mut self) -> Result<(), String>;
}

/// What the governed dispatch path decided about one nested tool call.
///
/// Every variant is evidence: the model's cell asked for something and the
/// governed layer either ran it or refused it for a stated reason. A refusal
/// is as important to record as an execution — "the cell tried to call `bash`
/// and was denied" is exactly the trail an operator needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchDecision {
    /// Durable admission recorded before any mutating or external effect.
    Admitted,
    /// The policy allowed it and the ToolRegistry ran it.
    Executed { success: bool },
    /// [`NestedCallPolicy`] denied it; the tool never ran.
    RefusedByPolicy {
        decision: hsm_agent_tools::ToolPolicyDecision,
    },
    /// An `mcp__` tool was called before any `tool_search` activated it.
    RefusedNotActivated,
    /// Activated, but the server has no registered governed transport.
    RefusedNoTransport,
    /// Admitted and dispatched, but the transport failed or timed out — the
    /// remote execution outcome is UNKNOWN, which is different from an
    /// executed-and-failed tool.
    TransportFailed,
    /// The name is not in the registry.
    UnknownTool,
    /// Arguments could not be decoded for the tool.
    InvalidArguments,
    /// The built-in deferred-tool search ran.
    ToolSearch { success: bool },
}

/// One nested-dispatch evidence record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchReceipt {
    pub session_id: String,
    pub cell_id: u64,
    pub call_id: u64,
    pub tool_name: String,
    /// Exact typed decision resolved before this dispatch step. The durable
    /// sink persists bounded evidence but never the call arguments.
    pub tool_policy: hsm_agent_tools::ToolPolicyDecision,
    pub decision: DispatchDecision,
    pub execution_outcome: Option<hsm_agent_tools::ToolOutcome>,
    pub cleanup: Option<hsm_agent_tools::CleanupStatus>,
}

/// Sink for per-call capability evidence. The production implementation
/// projects into `governance_events`; tests use a recording fake. Kept as a
/// seam so this driver stays free of Postgres.
#[async_trait::async_trait]
pub trait DispatchReceipts: Send + Sync {
    async fn record(&self, receipt: DispatchReceipt) -> Result<(), String>;

    /// A paired span from one admitted call: the underlying invocation and
    /// the complete governed dispatch ending after its completion receipt.
    async fn record_latency(&self, _sample: DispatchLatencySample) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct DispatchLatencySample {
    pub session_id: String,
    pub cell_id: u64,
    pub call_id: u64,
    pub tool_name: String,
    pub baseline_ns: u64,
    pub instrumented_ns: u64,
}

/// Only explicit `store` values cross cell/process boundaries. JavaScript
/// globals, promises and unfinished tool calls are never checkpointed/replayed.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CodeModeCheckpoint {
    pub revision: u64,
    pub next_cell_id: u64,
    pub active_cell: Option<u64>,
    pub stored: HashMap<String, Value>,
}

impl Default for CodeModeCheckpoint {
    fn default() -> Self {
        Self {
            revision: 0,
            next_cell_id: 1,
            active_cell: None,
            stored: HashMap::new(),
        }
    }
}

impl CodeModeCheckpoint {
    pub fn validate(&self) -> Result<(), String> {
        if self.next_cell_id == 0
            || self.next_cell_id == u64::MAX
            || self
                .active_cell
                .is_some_and(|id| id == 0 || id.checked_add(1) != Some(self.next_cell_id))
        {
            return Err("invalid code-mode checkpoint cell sequence".into());
        }
        if self.stored.len() > 128 || self.stored.keys().any(|key| key.len() > 128) {
            return Err("code-mode store exceeds 128 keys or 128 bytes per key".into());
        }
        fn bounded(value: &Value, depth: usize) -> bool {
            depth <= 16
                && match value {
                    Value::Array(values) => values.iter().all(|v| bounded(v, depth + 1)),
                    Value::Object(values) => values.values().all(|v| bounded(v, depth + 1)),
                    _ => true,
                }
        }
        if !self.stored.values().all(|value| bounded(value, 0)) {
            return Err("code-mode store exceeds JSON depth 16".into());
        }
        let bytes = serde_json::to_vec(&self.stored).map_err(|error| error.to_string())?;
        if bytes.len() > 256 * 1024 {
            return Err("code-mode store exceeds 256 KiB".into());
        }
        Ok(())
    }
}

#[async_trait::async_trait]
pub trait CodeModeCheckpoints: Send + Sync {
    async fn load(&self) -> Result<CodeModeCheckpoint, String>;
    /// Compare-and-swap the revision. A stale process cannot publish a cell.
    async fn save(
        &self,
        expected_revision: u64,
        checkpoint: &CodeModeCheckpoint,
    ) -> Result<(), String>;
}

/// Result of one `exec` or `wait` observation window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeModeOutcome {
    /// Human-readable status + output block (upstream `with_status` shape).
    pub output: String,
    pub success: bool,
    /// `Some(cell_id)` when the cell is still running (yielded/timed out).
    pub running_cell: Option<u64>,
    /// Notifications emitted by the cell during this window.
    pub notifications: Vec<String>,
    /// Nested tool calls dispatched during this window.
    pub nested_calls: usize,
}

struct LiveCell {
    session: CellSession,
    nested_calls_total: usize,
}

/// Drives governed code-mode cells over an injected host transport, routing
/// every nested tool call through the policy gate, the Phase 4 [`Tools`]
/// registry, and the Phase 6 deferred catalog.
pub struct CodeModeDriver<T: CodeModeHostTransport, P: NestedCallPolicy + Send + Sync> {
    transport: T,
    policy: P,
    tools: Arc<Tools>,
    discovery: Arc<McpDiscovery>,
    checkpoint: CodeModeCheckpoint,
    checkpoints: Option<Arc<dyn CodeModeCheckpoints>>,
    stored: HashMap<String, Value>,
    session_id: String,
    live: Option<LiveCell>,
    /// Mandatory durable evidence sink. A call cannot execute unless its
    /// admission receipt persists first.
    receipts: Arc<dyn DispatchReceipts>,
}

impl<T: CodeModeHostTransport, P: NestedCallPolicy + Send + Sync> CodeModeDriver<T, P> {
    pub fn new(
        transport: T,
        policy: P,
        tools: Arc<Tools>,
        discovery: Arc<McpDiscovery>,
        session_id: impl Into<String>,
        receipts: Arc<dyn DispatchReceipts>,
    ) -> Self {
        discovery.insert_native_definitions(tools.definitions());
        Self {
            transport,
            policy,
            tools,
            discovery,
            checkpoint: CodeModeCheckpoint::default(),
            checkpoints: None,
            stored: HashMap::new(),
            session_id: session_id.into(),
            live: None,
            receipts,
        }
    }

    /// Restore settled explicit state. An interrupted cell needs reconciliation;
    /// rebuilding a session must never silently replay its nested effects.
    pub async fn restore_checkpoints(
        mut self,
        checkpoints: Arc<dyn CodeModeCheckpoints>,
    ) -> Result<Self, String> {
        let restored = async {
            let checkpoint = checkpoints.load().await?;
            checkpoint.validate()?;
            if checkpoint.active_cell.is_some() {
                return Err("code-mode cell was interrupted; reconciliation is required before a new session".into());
            }
            Ok(checkpoint)
        }.await;
        let checkpoint = match restored {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                let _ = self.transport.terminate().await;
                return Err(error);
            }
        };
        self.stored = checkpoint.stored.clone();
        self.checkpoint = checkpoint;
        self.checkpoints = Some(checkpoints);
        Ok(self)
    }

    async fn persist_cell(
        &mut self,
        active_cell: Option<u64>,
        stored: HashMap<String, Value>,
    ) -> Result<(), String> {
        let mut next = self.checkpoint.clone();
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or("code-mode checkpoint revision exhausted")?;
        next.active_cell = active_cell;
        next.stored = stored;
        next.validate()?;
        if let Some(checkpoints) = &self.checkpoints {
            checkpoints.save(self.checkpoint.revision, &next).await?;
        }
        self.stored = next.stored.clone();
        self.checkpoint = next;
        Ok(())
    }

    async fn settle_stored(&mut self, stored: HashMap<String, Value>) -> Result<(), String> {
        let mut merged = self.stored.clone();
        hsm_agent_tools::code_mode::merge_stored(&mut merged, stored);
        // Reject oversized state without losing the known cell termination.
        let mut candidate = self.checkpoint.clone();
        candidate.stored = merged.clone();
        if let Err(error) = candidate.validate() {
            self.persist_cell(None, self.stored.clone()).await?;
            return Err(error);
        }
        self.persist_cell(None, merged).await
    }

    /// Read-only transport diagnostics, used by live boundary probes to
    /// inspect executor-owned sandbox and evidence attestations.
    #[must_use]
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Records one dispatch decision. Persistence failure is authoritative:
    /// callers must refuse admission or surface an unresolved outcome.
    async fn receipt(
        &self,
        cell_id: u64,
        call_id: u64,
        tool_name: &str,
        tool_policy: &hsm_agent_tools::ToolPolicyDecision,
        decision: DispatchDecision,
    ) -> Result<(), String> {
        // `Executed`/`TransportFailed` never reach this method: both real
        // completion sites call `receipt_with_evidence` directly with their
        // own execution outcome and cleanup status. Every decision that is
        // actually passed here carries no completion outcome yet.
        self.receipt_with_evidence(
            cell_id,
            call_id,
            tool_name,
            tool_policy,
            decision,
            None,
            None,
        )
        .await
    }

    async fn receipt_with_evidence(
        &self,
        cell_id: u64,
        call_id: u64,
        tool_name: &str,
        tool_policy: &hsm_agent_tools::ToolPolicyDecision,
        decision: DispatchDecision,
        execution_outcome: Option<hsm_agent_tools::ToolOutcome>,
        cleanup: Option<hsm_agent_tools::CleanupStatus>,
    ) -> Result<(), String> {
        self.receipts
            .record(DispatchReceipt {
                session_id: self.session_id.clone(),
                cell_id,
                call_id,
                tool_name: tool_name.to_owned(),
                tool_policy: tool_policy.clone(),
                decision,
                execution_outcome,
                cleanup,
            })
            .await
    }

    /// The compact prompt surface: `exec`, `wait`, and `tool_search` only.
    /// The deferred catalog's tools stay OUT of the prompt until activated —
    /// that is the Phase 6 contract; activated definitions are added by the
    /// embedder via [`CodeModeDriver::activated_definitions`].
    #[must_use]
    pub fn initial_definitions(&self, sources: &[(String, Option<String>)]) -> Vec<ToolDefinition> {
        let tool_search = hsm_agent_tools::tool_search::tool_search_definition(sources);
        vec![exec_definition(), wait_definition(), tool_search]
    }

    /// Definitions of deferred tools a search has activated.
    #[must_use]
    pub fn activated_definitions(&self) -> Vec<ToolDefinition> {
        self.discovery.available_definitions()
    }

    /// Starts a cell from raw `exec` source (optionally pragma-led) and
    /// observes it until terminal, yield, or the yield deadline.
    pub async fn exec(&mut self, source: &str) -> CodeModeOutcome {
        let started_at = Instant::now();
        if self.live.is_some() {
            return failed(
                started_at,
                "a code-mode cell is already running; `wait` on it (or terminate it) first",
            );
        }
        let parsed = match parse_exec_source(source) {
            Ok(parsed) => parsed,
            Err(message) => return failed(started_at, &message),
        };
        // Validate purely-local arguments before any side effect (persisting
        // the checkpoint, sending the execute line) commits this cell as
        // started. This used to be checked only after persist_cell + send_line
        // had already durably marked active_cell=Some and started the live
        // cell, so an out-of-range yield_time_ms tore the cell down via
        // fail_host() without ever clearing the checkpoint: every later exec
        // then refused with "previous code-mode cell requires reconciliation",
        // and restore_checkpoints refused for the same reason, permanently
        // wedging the run's code mode over what is really just a bad argument.
        let yield_after = parsed
            .yield_time_ms
            .map_or(INITIAL_YIELD, Duration::from_millis);
        if yield_after > MAX_OBSERVATION_YIELD {
            return failed(started_at, "yield_time_ms exceeds the 60000 ms host limit");
        }
        if parsed.max_output_tokens.is_some() {
            return failed(
                started_at,
                "max_output_tokens is not supported; the configured output budget is applied",
            );
        }
        if self.checkpoint.active_cell.is_some() {
            return failed(
                started_at,
                "previous code-mode cell requires reconciliation",
            );
        }
        let cell_id = self.checkpoint.next_cell_id;
        let mut tool_metadata: Vec<Value> = Vec::new();
        let tool_search = hsm_agent_tools::tool_search::tool_search_definition(&[(
            "native".to_owned(),
            Some("in-process governed tools".to_owned()),
        )]);
        for definition in std::iter::once(tool_search).chain(self.discovery.available_definitions())
        {
            match serde_json::to_value(&definition) {
                Ok(value) => tool_metadata.push(value),
                Err(error) => {
                    return failed(
                        started_at,
                        &format!("failed to encode tool metadata: {error}"),
                    );
                }
            }
        }
        let message =
            ExecuteMessage::new(cell_id, &parsed.code, tool_metadata, self.stored.clone());
        let line = match encode_protocol_line(&message) {
            Ok(line) => line,
            Err(error) => return failed(started_at, &error.to_string()),
        };
        self.checkpoint.next_cell_id = match cell_id.checked_add(1) {
            Some(next) if next < u64::MAX => next,
            _ => return failed(started_at, "code-mode cell sequence exhausted"),
        };
        if let Err(error) = self.persist_cell(Some(cell_id), self.stored.clone()).await {
            self.checkpoint.next_cell_id = cell_id;
            return failed(
                started_at,
                &format!("code-mode checkpoint admission failed: {error}"),
            );
        }
        if let Err(error) = self.transport.send_line(line).await {
            // The checkpoint was just durably marked active for this
            // cell_id, but the executor usually never received the execute
            // line (the transport's session can be stale after a prior
            // terminate — e.g. HttpCodeModeTransport::terminate deletes its
            // remote session and nothing reopens it). Roll the checkpoint
            // back so this dispatch failure surfaces as an ordinary failed
            // `exec` instead of permanently requiring reconciliation.
            // The execute line may still have reached the executor (a send
            // error after delivery), so terminate defensively first. An
            // unconfirmed termination is logged by `fail_host` and reported
            // in the error, but it does not keep the checkpoint wedged: the
            // common cause of this failure is a remote session that is
            // already gone, where termination cannot be confirmed either.
            let termination_note = if self.fail_host().await {
                ""
            } else {
                "; executor termination could not be confirmed"
            };
            return match self.persist_cell(None, self.stored.clone()).await {
                Ok(()) => failed(
                    started_at,
                    &format!("failed to start code-mode cell: {error}{termination_note}"),
                ),
                Err(rollback_error) => failed(
                    started_at,
                    &format!(
                        "failed to start code-mode cell: {error}{termination_note}; checkpoint rollback also \
                         failed ({rollback_error}), reconciliation is required"
                    ),
                ),
            };
        }
        self.live = Some(LiveCell {
            session: CellSession::new(cell_id),
            nested_calls_total: 0,
        });
        self.observe(started_at, yield_after).await
    }

    /// `wait` tool: resumes, re-times, or terminates the parked cell.
    pub async fn wait(&mut self, arguments_json: &str) -> CodeModeOutcome {
        let started_at = Instant::now();
        let arguments = match WaitArguments::parse(arguments_json) {
            Ok(arguments) => arguments,
            Err(message) => return failed(started_at, &message),
        };
        if arguments.max_tokens.is_some() {
            return failed(
                started_at,
                "max_tokens is not supported by wait; the configured output budget is applied",
            );
        }
        let cell_id = match arguments.numeric_cell_id() {
            Ok(cell_id) => cell_id,
            Err(message) => return failed(started_at, &message),
        };
        let live_id = self.live.as_ref().map(|live| live.session.cell_id());
        if live_id != Some(cell_id) {
            return failed(started_at, &format!("exec cell {cell_id} was not found"));
        }
        if arguments.terminate {
            if let Err(error) = self.transport.terminate().await {
                return failed(
                    started_at,
                    &format!("code-mode termination could not be confirmed: {error}"),
                );
            }
            self.live = None;
            if let Err(error) = self.persist_cell(None, self.stored.clone()).await {
                return failed(
                    started_at,
                    &format!("code-mode termination checkpoint failed: {error}"),
                );
            }
            return CodeModeOutcome {
                output: format!(
                    "Script terminated\nWall time {:.1} seconds\nOutput:\nexec cell {cell_id} was terminated",
                    started_at.elapsed().as_secs_f64()
                ),
                success: true,
                running_cell: None,
                notifications: Vec::new(),
                nested_calls: 0,
            };
        }
        let yield_after = arguments
            .yield_time_ms
            .map_or(DEFAULT_WAIT_YIELD, Duration::from_millis);
        if yield_after > MAX_OBSERVATION_YIELD {
            return failed(started_at, "yield_time_ms exceeds the 60000 ms host limit");
        }
        self.observe(started_at, yield_after).await
    }

    /// Reads host events until the cell yields, terminates, fails, or the
    /// deadline passes (upstream `observe_cell`).
    async fn observe(&mut self, started_at: Instant, yield_after: Duration) -> CodeModeOutcome {
        let deadline = tokio::time::Instant::now() + yield_after;
        let mut notifications = Vec::new();
        let mut nested_calls = 0_usize;
        loop {
            let Some(live) = self.live.as_mut() else {
                return failed(started_at, "no live code-mode cell");
            };
            let cell_id = live.session.cell_id();
            let received = match tokio::time::timeout_at(deadline, self.transport.recv_line()).await
            {
                // Deadline: the cell keeps running; control returns to the
                // model with the wait handle.
                Err(_) => {
                    return running(started_at, cell_id, notifications, nested_calls);
                }
                Ok(Ok(received)) => received,
                Ok(Err(error)) => {
                    self.fail_host().await;
                    return failed(
                        started_at,
                        &format!("failed to read local code-mode host: {error}"),
                    );
                }
            };
            let Some(line) = received else {
                // EOF: a terminal exits this loop immediately, so reaching
                // end-of-stream here is always the ended-before-result
                // failure (`CellSession::on_eof` semantics).
                self.live = None;
                return failed(started_at, "local code-mode cell ended before a result");
            };
            let event = match serde_json::from_slice::<RuntimeEvent>(&line) {
                Ok(event) => event,
                Err(error) => {
                    self.fail_host().await;
                    return failed(
                        started_at,
                        &format!("local code-mode host emitted invalid JSON: {error}"),
                    );
                }
            };
            let action = match self
                .live
                .as_mut()
                .expect("live cell")
                .session
                .on_event(event)
            {
                Ok(action) => action,
                Err(error) => {
                    self.fail_host().await;
                    return failed(started_at, &error.to_string());
                }
            };
            match action {
                CellAction::DispatchNestedCall { id, name, input } => {
                    let Some(live) = self.live.as_mut() else {
                        return failed(started_at, "no live code-mode cell");
                    };
                    live.nested_calls_total += 1;
                    if live.nested_calls_total > MAX_CELL_NESTED_CALLS {
                        self.fail_host().await;
                        return failed(started_at, "code-mode cell exceeded its nested-tool limit");
                    }
                    nested_calls += 1;
                    let response = self.dispatch_nested(cell_id, id, &name, input).await;
                    let line = match encode_protocol_line(&response) {
                        Ok(line) => line,
                        Err(error) => {
                            self.fail_host().await;
                            return failed(started_at, &error.to_string());
                        }
                    };
                    if let Err(error) = self.transport.send_line(line).await {
                        self.fail_host().await;
                        return failed(
                            started_at,
                            &format!("failed to return a nested tool result: {error}"),
                        );
                    }
                }
                CellAction::Notify { text } => {
                    let bytes = notifications.iter().map(String::len).sum::<usize>() + text.len();
                    if notifications.len() >= MAX_NOTIFICATIONS_PER_OBSERVATION
                        || bytes > MAX_NOTIFICATION_BYTES_PER_OBSERVATION
                    {
                        self.fail_host().await;
                        return failed(
                            started_at,
                            "code-mode cell exceeded its notification output limit",
                        );
                    }
                    notifications.push(text);
                }
                CellAction::Yielded { content } => {
                    return CodeModeOutcome {
                        output: with_status(
                            &format!("Script running with cell ID {cell_id}"),
                            started_at,
                            &content,
                        ),
                        success: true,
                        running_cell: Some(cell_id),
                        notifications,
                        nested_calls,
                    };
                }
                CellAction::Completed { content, stored } => {
                    self.live = None;
                    if let Err(error) = self.settle_stored(stored).await {
                        return failed(
                            started_at,
                            &format!("code-mode state checkpoint failed: {error}"),
                        );
                    }
                    return CodeModeOutcome {
                        output: with_status("Script completed", started_at, &content),
                        success: true,
                        running_cell: None,
                        notifications,
                        nested_calls,
                    };
                }
                CellAction::ScriptFailed {
                    message,
                    content,
                    stored,
                } => {
                    self.live = None;
                    if let Err(error) = self.settle_stored(stored).await {
                        return failed(
                            started_at,
                            &format!("code-mode state checkpoint failed: {error}"),
                        );
                    }
                    let mut content = content;
                    content.push(Value::String(format!("Script error:\n{message}")));
                    return CodeModeOutcome {
                        output: with_status("Script failed", started_at, &content),
                        success: false,
                        running_cell: None,
                        notifications,
                        nested_calls,
                    };
                }
            }
        }
    }

    /// Routes one nested tool call: `tool_search` → catalog; `mcp__` names →
    /// deferred-activation gate; everything else → policy gate → registry.
    async fn dispatch_nested(
        &mut self,
        cell_id: u64,
        call_id: u64,
        name: &str,
        input: Value,
    ) -> ToolResultMessage {
        let dispatch_started = Instant::now();
        // Every branch, including tool_search and deferred MCP, crosses the
        // same capability boundary before it can inspect or mutate runtime
        // state.
        let policy_decision = self.policy.decide(name, &input);
        if !policy_decision.is_executable() {
            let reason = policy_decision
                .decisive_evidence()
                .first()
                .map(|evidence| evidence.reason_code.clone())
                .unwrap_or_else(|| "nested_tool_denied".into());
            if let Err(error) = self
                .receipt(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    DispatchDecision::RefusedByPolicy {
                        decision: policy_decision.clone(),
                    },
                )
                .await
            {
                return admission_evidence_failure(cell_id, call_id, &error);
            }
            return refusal_result_message(cell_id, call_id, &reason);
        }

        if name == TOOL_SEARCH_NAME {
            let parsed: Result<SearchInput, _> = serde_json::from_value(input);
            let search = match parsed {
                Ok(search) => search,
                Err(error) => {
                    if let Err(receipt_error) = self
                        .receipt(
                            cell_id,
                            call_id,
                            name,
                            &policy_decision,
                            DispatchDecision::InvalidArguments,
                        )
                        .await
                    {
                        return admission_evidence_failure(cell_id, call_id, &receipt_error);
                    }
                    return ToolResultMessage::not_started(
                        cell_id,
                        call_id,
                        Value::String(format!("invalid tool_search arguments: {error}")),
                    );
                }
            };
            let invalid = if search.query.trim().is_empty() {
                Some("query must not be empty")
            } else if search.limit == Some(0) {
                Some("limit must be greater than zero")
            } else {
                None
            };
            if let Some(message) = invalid {
                if let Err(receipt_error) = self
                    .receipt(
                        cell_id,
                        call_id,
                        name,
                        &policy_decision,
                        DispatchDecision::InvalidArguments,
                    )
                    .await
                {
                    return admission_evidence_failure(cell_id, call_id, &receipt_error);
                }
                return ToolResultMessage::not_started(
                    cell_id,
                    call_id,
                    Value::String(format!("invalid tool_search arguments: {message}")),
                );
            }
            if let Err(error) = self
                .receipt(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    DispatchDecision::Admitted,
                )
                .await
            {
                return admission_evidence_failure(cell_id, call_id, &error);
            }
            let message = match self.discovery.search(&search.query, search.limit).await {
                Ok(response) => match serde_json::to_value(&response) {
                    Ok(value) => ToolResultMessage::new(cell_id, call_id, value, true),
                    Err(error) => ToolResultMessage::new(
                        cell_id,
                        call_id,
                        Value::String(format!("failed to encode search result: {error}")),
                        false,
                    ),
                },
                Err(message) => {
                    ToolResultMessage::new(cell_id, call_id, Value::String(message), false)
                }
            };
            if let Err(error) = self
                .receipt(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    DispatchDecision::ToolSearch {
                        success: message.success,
                    },
                )
                .await
            {
                return completion_evidence_failure(cell_id, call_id, &error);
            }
            return message;
        }

        // NOTE: the deferred "must be activated by tool_search" contract is
        // enforced for `mcp__` tools by the block directly below, which refuses
        // an unactivated MCP tool with the same `RefusedNotActivated` decision.
        // A copy of that check used to sit here without the `mcp__` guard, which
        // meant it also swallowed in-process tools (`read` came back
        // `RefusedNotActivated`, and the message called it a "deferred tool"),
        // classified unknown names as not-activated instead of `UnknownTool`,
        // and made the `mcp__` branch below unreachable for that case. Native
        // tools are dispatched on their own admission path, so the contract is
        // scoped to the deferred catalogue where it belongs.

        if name.starts_with("mcp__") {
            // Deferred contract: only a search-activated tool may be called.
            let Some((entry, caller)) = self.discovery.active_binding(name) else {
                if let Err(error) = self
                    .receipt(
                        cell_id,
                        call_id,
                        name,
                        &policy_decision,
                        DispatchDecision::RefusedNotActivated,
                    )
                    .await
                {
                    return admission_evidence_failure(cell_id, call_id, &error);
                }
                return refusal_result_message(
                    cell_id,
                    call_id,
                    &format!("deferred MCP tool {name} was not activated by tool_search"),
                );
            };
            // Activated, but the server has no registered governed transport
            // (its discovery failed, or none was configured). Fail closed and
            // say so — never pretend the call ran.
            let Some(caller) = caller else {
                if let Err(error) = self
                    .receipt(
                        cell_id,
                        call_id,
                        name,
                        &policy_decision,
                        DispatchDecision::RefusedNoTransport,
                    )
                    .await
                {
                    return admission_evidence_failure(cell_id, call_id, &error);
                }
                return ToolResultMessage::not_started(
                    cell_id,
                    call_id,
                    Value::String(format!(
                        "MCP tool {name} is activated but its server has no governed transport"
                    )),
                );
            };
            let Value::Object(arguments) = input else {
                if let Err(error) = self
                    .receipt(
                        cell_id,
                        call_id,
                        name,
                        &policy_decision,
                        DispatchDecision::InvalidArguments,
                    )
                    .await
                {
                    return admission_evidence_failure(cell_id, call_id, &error);
                }
                return ToolResultMessage::not_started(
                    cell_id,
                    call_id,
                    Value::String(format!("MCP tool {name} requires an object argument")),
                );
            };
            if let Err(error) = self
                .receipt(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    DispatchDecision::Admitted,
                )
                .await
            {
                return admission_evidence_failure(cell_id, call_id, &error);
            }
            let underlying_started = Instant::now();
            let (value, outcome, cleanup, decision) =
                match caller.call_tool(&entry.remote_name, arguments).await {
                    Ok(result) => {
                        let success = !result.is_error;
                        (
                            serde_json::json!({
                                "content": result.content,
                                "structuredContent": result.structured_content,
                                "isError": result.is_error,
                            }),
                            if success {
                                hsm_agent_tools::ToolOutcome::Succeeded
                            } else {
                                hsm_agent_tools::ToolOutcome::Failed
                            },
                            hsm_agent_tools::CleanupStatus::NotRequired,
                            DispatchDecision::Executed { success },
                        )
                    }
                    // The remote outcome is unknown: never receipt this as
                    // "executed" (independent-review N3).
                    Err(error) => (
                        Value::String(format!("MCP tool {name} transport failure: {error}")),
                        hsm_agent_tools::ToolOutcome::Unknown,
                        hsm_agent_tools::CleanupStatus::Unspecified,
                        DispatchDecision::TransportFailed,
                    ),
                };
            let baseline_ns = underlying_started
                .elapsed()
                .as_nanos()
                .min(u64::MAX as u128) as u64;
            let executed = matches!(decision, DispatchDecision::Executed { .. });
            if let Err(error) = self
                .receipt_with_evidence(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    decision,
                    Some(outcome.clone()),
                    Some(cleanup),
                )
                .await
            {
                return completion_evidence_failure(cell_id, call_id, &error);
            }
            if executed {
                self.record_dispatch_latency(cell_id, call_id, name, baseline_ns, dispatch_started)
                    .await;
            }
            return ToolResultMessage::with_evidence(cell_id, call_id, value, outcome, cleanup);
        }

        let Some(tool) = self.tools.get(name).cloned() else {
            if let Err(error) = self
                .receipt(
                    cell_id,
                    call_id,
                    name,
                    &policy_decision,
                    DispatchDecision::UnknownTool,
                )
                .await
            {
                return admission_evidence_failure(cell_id, call_id, &error);
            }
            return ToolResultMessage::not_started(
                cell_id,
                call_id,
                Value::String(format!("unknown tool: {name}")),
            );
        };
        let tool_input = match ToolInput::function(&input) {
            Ok(tool_input) => tool_input,
            Err(error) => {
                if let Err(receipt_error) = self
                    .receipt(
                        cell_id,
                        call_id,
                        name,
                        &policy_decision,
                        DispatchDecision::InvalidArguments,
                    )
                    .await
                {
                    return admission_evidence_failure(cell_id, call_id, &receipt_error);
                }
                return ToolResultMessage::not_started(
                    cell_id,
                    call_id,
                    Value::String(format!("invalid tool arguments: {error}")),
                );
            }
        };
        if let Err(error) = self
            .receipt(
                cell_id,
                call_id,
                name,
                &policy_decision,
                DispatchDecision::Admitted,
            )
            .await
        {
            return admission_evidence_failure(cell_id, call_id, &error);
        }
        let nested_call_id = format!("code-{cell_id}-{call_id}");
        let underlying_started = Instant::now();
        let execution = tool
            .execute(
                tool_input,
                ToolContext {
                    session_id: &self.session_id,
                    call_id: &nested_call_id,
                },
            )
            .await;
        let baseline_ns = underlying_started
            .elapsed()
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        if let Err(error) = self
            .receipt_with_evidence(
                cell_id,
                call_id,
                name,
                &policy_decision,
                DispatchDecision::Executed {
                    success: execution.success(),
                },
                Some(execution.outcome.clone()),
                Some(execution.cleanup),
            )
            .await
        {
            return completion_evidence_failure(cell_id, call_id, &error);
        }
        self.record_dispatch_latency(cell_id, call_id, name, baseline_ns, dispatch_started)
            .await;
        // Upstream `execution.value()`: JSON output stays JSON, otherwise the
        // raw text travels as a string.
        let value = serde_json::from_str::<Value>(&execution.output)
            .unwrap_or(Value::String(execution.output.clone()));
        ToolResultMessage::from_execution(cell_id, call_id, value, &execution)
    }

    async fn record_dispatch_latency(
        &self,
        cell_id: u64,
        call_id: u64,
        tool_name: &str,
        baseline_ns: u64,
        dispatch_started: Instant,
    ) {
        let sample = DispatchLatencySample {
            session_id: self.session_id.clone(),
            cell_id,
            call_id,
            tool_name: tool_name.to_owned(),
            baseline_ns,
            instrumented_ns: dispatch_started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        };
        if let Err(error) = self.receipts.record_latency(sample).await {
            tracing::warn!(%error, "code-mode latency sample unavailable");
        }
    }

    /// Host-level failure: terminate the transport and drop the live cell so
    /// a poisoned host is never reused (upstream discards an unhealthy host).
    async fn fail_host(&mut self) -> bool {
        // Best-effort cleanup: a failed/unconfirmed termination here must not
        // be silent, because unlike `wait`'s terminate branch (which keeps
        // the cell live when confirmation fails) this always clears `live`,
        // so an unconfirmed termination is the only surviving evidence that
        // a sandboxed cell may still be running.
        if let Err(error) = self.transport.terminate().await {
            tracing::warn!(
                target: "hsm.code_mode",
                session_id = %self.session_id,
                %error,
                "code-mode host termination could not be confirmed while failing the host; a sandboxed cell may be orphaned"
            );
            return false;
        }
        self.live = None;
        true
    }
}

fn admission_evidence_failure(cell_id: u64, call_id: u64, error: &str) -> ToolResultMessage {
    ToolResultMessage::not_started(
        cell_id,
        call_id,
        Value::String(format!(
            "tool call refused because durable dispatch evidence failed: {error}"
        )),
    )
}

fn completion_evidence_failure(cell_id: u64, call_id: u64, error: &str) -> ToolResultMessage {
    ToolResultMessage::unknown(
        cell_id,
        call_id,
        Value::String(format!(
            "tool outcome requires reconciliation because durable completion evidence failed: {error}"
        )),
    )
}

fn exec_definition() -> ToolDefinition {
    ToolDefinition::function(
        "exec",
        "Runs JavaScript in the governed code-mode host. Provide raw JS source, \
         optionally led by `// @exec: {\"yield_time_ms\": …}`. \
         Call registered tools as `tools[name](arguments)`.",
        serde_json::json!({
            "type": "object",
            "properties": {
                "source": { "type": "string", "description": "Raw JavaScript source." }
            },
            "required": ["source"],
            "additionalProperties": false
        }),
    )
}

fn wait_definition() -> ToolDefinition {
    ToolDefinition::function(
        "wait",
        "Waits on a yielded `exec` cell and returns new output or completion. \
         Use only after `exec` returns `Script running with cell ID …`.",
        serde_json::json!({
            "type": "object",
            "properties": {
                "cell_id": { "type": "string", "description": "Identifier of the running exec cell." },
                "yield_time_ms": { "type": "number" },
                "terminate": { "type": "boolean" }
            },
            "required": ["cell_id"],
            "additionalProperties": false
        }),
    )
}

fn render_content(content: &[Value]) -> String {
    content
        .iter()
        .map(|item| match item {
            Value::String(text) => text.clone(),
            Value::Object(object) => object
                .get("text")
                .and_then(Value::as_str)
                .map_or_else(|| item.to_string(), str::to_owned),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn with_status(status: &str, started_at: Instant, content: &[Value]) -> String {
    let header = format!(
        "{status}\nWall time {:.1} seconds\nOutput:\n",
        started_at.elapsed().as_secs_f64()
    );
    if content.is_empty() {
        header
    } else {
        // The cell's output is budgeted BEFORE it reaches the model: a runaway
        // script must not blow the context window. Truncation keeps the head
        // and tail, so the opening context and the final result/error both
        // survive. The status header is outside the budget so it is never the
        // thing that gets cut.
        let rendered = hsm_agent_tools::code_mode::truncate_output_text(
            &render_content(content),
            Some(OUTPUT_TOKEN_BUDGET),
        );
        format!("{header}{rendered}")
    }
}

fn failed(started_at: Instant, message: &str) -> CodeModeOutcome {
    CodeModeOutcome {
        output: format!(
            "Script failed\nWall time {:.1} seconds\nOutput:\n{message}",
            started_at.elapsed().as_secs_f64()
        ),
        success: false,
        running_cell: None,
        notifications: Vec::new(),
        nested_calls: 0,
    }
}

fn running(
    started_at: Instant,
    cell_id: u64,
    notifications: Vec<String>,
    nested_calls: usize,
) -> CodeModeOutcome {
    CodeModeOutcome {
        output: with_status(
            &format!("Script running with cell ID {cell_id}"),
            started_at,
            &[],
        ),
        success: true,
        running_cell: Some(cell_id),
        notifications,
        nested_calls,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use hsm_agent_tools::tool_search::DeferredToolEntry;
    use hsm_agent_tools::{Tool, ToolExecution};
    use serde_json::{json, Map};

    use super::*;

    /// Scripted host: pops queued inbound lines, records outbound lines.
    struct FakeHost {
        inbound: VecDeque<Vec<u8>>,
        outbound: Vec<Value>,
        terminated: bool,
        /// When true, `recv_line` on an empty queue pends forever (so the
        /// observation deadline fires) instead of reporting EOF.
        pend_when_empty: bool,
        terminate_error: Option<String>,
        /// When true, the *next* `send_line` call fails and resets this back
        /// to `false` (models a transport whose session went stale, e.g.
        /// after `HttpCodeModeTransport::terminate` deleted it server-side).
        fail_next_send: bool,
    }

    impl FakeHost {
        fn scripted(events: &[Value]) -> Self {
            Self {
                inbound: events
                    .iter()
                    .map(|event| serde_json::to_vec(event).unwrap())
                    .collect(),
                outbound: Vec::new(),
                terminated: false,
                pend_when_empty: false,
                terminate_error: None,
                fail_next_send: false,
            }
        }
    }

    #[async_trait::async_trait]
    impl CodeModeHostTransport for &mut FakeHost {
        async fn send_line(&mut self, line: Vec<u8>) -> Result<(), String> {
            if self.fail_next_send {
                self.fail_next_send = false;
                return Err("session not found".to_owned());
            }
            let mut line = line;
            line.pop(); // strip newline
            self.outbound
                .push(serde_json::from_slice(&line).expect("outbound json"));
            Ok(())
        }

        async fn recv_line(&mut self) -> Result<Option<Vec<u8>>, String> {
            match self.inbound.pop_front() {
                Some(line) => Ok(Some(line)),
                None if self.pend_when_empty => {
                    std::future::pending::<()>().await;
                    unreachable!()
                }
                None => Ok(None),
            }
        }

        async fn terminate(&mut self) -> Result<(), String> {
            if let Some(error) = &self.terminate_error {
                return Err(error.clone());
            }
            self.terminated = true;
            Ok(())
        }
    }

    struct CountingReadTool(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl Tool for CountingReadTool {
        fn name(&self) -> &str {
            "read"
        }
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function("read", "Reads a file", json!({"type": "object"}))
        }
        async fn execute(&self, _input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
            self.0.fetch_add(1, Ordering::SeqCst);
            ToolExecution::text(r#"{"bytes": 42}"#)
        }
    }

    struct UnknownReadTool;

    #[async_trait::async_trait]
    impl Tool for UnknownReadTool {
        fn name(&self) -> &str {
            "read"
        }
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function("read", "Reads a file", json!({"type": "object"}))
        }
        async fn execute(&self, _input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
            ToolExecution::unknown("read transport ended after dispatch")
        }
    }

    struct RecordingCallIdTool(Arc<std::sync::Mutex<Vec<String>>>);

    #[async_trait::async_trait]
    impl Tool for RecordingCallIdTool {
        fn name(&self) -> &str {
            "read"
        }
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function("read", "Reads a file", json!({"type": "object"}))
        }
        async fn execute(&self, _input: ToolInput, context: ToolContext<'_>) -> ToolExecution {
            self.0
                .lock()
                .expect("call-id mutex")
                .push(context.call_id.to_owned());
            ToolExecution::text("ok")
        }
    }

    fn tools(counter: &Arc<AtomicUsize>) -> Arc<Tools> {
        Arc::new(
            Tools::builder()
                .tool(CountingReadTool(Arc::clone(counter)))
                .build()
                .unwrap(),
        )
    }

    fn allow_all(_name: &str, _input: &Value) -> Result<(), String> {
        Ok(())
    }

    #[derive(Default)]
    struct RecordingReceipts {
        seen: std::sync::Mutex<Vec<DispatchReceipt>>,
        latency: std::sync::Mutex<Vec<DispatchLatencySample>>,
        fail: bool,
        fail_on: Option<DispatchDecision>,
    }

    #[async_trait::async_trait]
    impl DispatchReceipts for RecordingReceipts {
        async fn record(&self, receipt: DispatchReceipt) -> Result<(), String> {
            if self.fail || self.fail_on.as_ref() == Some(&receipt.decision) {
                return Err("test evidence store unavailable".to_owned());
            }
            self.seen.lock().expect("receipts mutex").push(receipt);
            Ok(())
        }

        async fn record_latency(&self, sample: DispatchLatencySample) -> Result<(), String> {
            self.latency.lock().expect("latency mutex").push(sample);
            Ok(())
        }
    }

    fn test_driver<T, P>(
        transport: T,
        policy: P,
        tools: Arc<Tools>,
        discovery: Arc<McpDiscovery>,
        session_id: impl Into<String>,
    ) -> CodeModeDriver<T, P>
    where
        T: CodeModeHostTransport,
        P: NestedCallPolicy + Send + Sync,
    {
        CodeModeDriver::new(
            transport,
            policy,
            tools,
            discovery,
            session_id,
            Arc::new(RecordingReceipts::default()),
        )
    }

    fn drive_entry() -> DeferredToolEntry {
        let mut schema = Map::new();
        schema.insert("type".to_owned(), json!("object"));
        DeferredToolEntry::new(
            "drive",
            "files_search",
            None,
            "Search files in Google Drive",
            &schema,
            None,
        )
    }

    /// Discovery with the drive server completed but NO transport registered
    /// — the fail-closed no-transport posture.
    fn catalog_with_drive() -> Arc<McpDiscovery> {
        let discovery = McpDiscovery::new(1, Duration::from_secs(5));
        discovery.complete_server_metadata_only("drive", vec![drive_entry()]);
        discovery
    }

    struct CountingDiscoveryStarter(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl super::super::mcp_discovery::McpDiscoveryStarter for CountingDiscoveryStarter {
        async fn start(&self, discovery: &McpDiscovery) {
            self.0.fetch_add(1, Ordering::SeqCst);
            discovery.complete_server_metadata_only("drive", vec![drive_entry()]);
        }
    }

    fn dormant_catalog_with_drive(starts: &Arc<AtomicUsize>) -> Arc<McpDiscovery> {
        McpDiscovery::new_dormant(
            1,
            Duration::from_secs(5),
            Arc::new(CountingDiscoveryStarter(Arc::clone(starts))),
        )
    }

    /// Discovery with the drive server connected through a scripted caller.
    fn catalog_with_connected_drive(is_error: bool) -> Arc<McpDiscovery> {
        connected_drive(ScriptedOutcome::Result { is_error })
    }

    fn catalog_with_failing_transport() -> Arc<McpDiscovery> {
        connected_drive(ScriptedOutcome::TransportError)
    }

    #[derive(Clone, Copy)]
    enum ScriptedOutcome {
        Result { is_error: bool },
        TransportError,
    }

    fn connected_drive(outcome: ScriptedOutcome) -> Arc<McpDiscovery> {
        struct ScriptedCaller {
            outcome: ScriptedOutcome,
        }
        #[async_trait::async_trait]
        impl super::super::mcp_discovery::McpToolCaller for ScriptedCaller {
            async fn call_tool(
                &self,
                remote_name: &str,
                arguments: Map<String, Value>,
            ) -> Result<hsm_agent_tools::mcp_protocol::McpToolCallResult, String> {
                let is_error = match self.outcome {
                    ScriptedOutcome::Result { is_error } => is_error,
                    ScriptedOutcome::TransportError => {
                        return Err("scripted transport failure".to_owned());
                    }
                };
                Ok(hsm_agent_tools::mcp_protocol::McpToolCallResult {
                    content: vec![json!({
                        "type": "text",
                        "text": format!(
                            "remote:{remote_name}:{}",
                            arguments.get("q").and_then(Value::as_str).unwrap_or("")
                        ),
                    })],
                    structured_content: None,
                    is_error,
                    text: String::new(),
                })
            }
        }
        let discovery = McpDiscovery::new(1, Duration::from_secs(5));
        discovery.complete_server_connected(
            "drive",
            vec![drive_entry()],
            Arc::new(ScriptedCaller { outcome }),
        );
        discovery
    }

    #[tokio::test]
    async fn exec_round_trip_dispatches_nested_calls_and_merges_stored() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {"path": "f"}}),
            json!({"type": "done", "cell_id": 1, "content": [{"type": "input_text", "text": "42"}],
                   "stored": {"answer": 42}}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver.exec("console.log(1)").await;
        assert!(outcome.success, "outcome: {}", outcome.output);
        assert!(outcome.output.starts_with("Script completed"));
        assert_eq!(outcome.nested_calls, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(driver.stored["answer"], 42);
        drop(driver);

        // Wire fidelity: execute message first, then the JSON tool result.
        assert_eq!(host.outbound[0]["type"], "execute");
        assert_eq!(host.outbound[0]["cell_id"], 1);
        assert_eq!(host.outbound[1]["type"], "tool_result");
        assert_eq!(host.outbound[1]["value"], json!({"bytes": 42}));
        assert_eq!(host.outbound[1]["success"], json!(true));
        assert_eq!(host.outbound[1]["outcome"]["status"], "succeeded");
        assert_eq!(host.outbound[1]["cleanup"], "not_required");
    }

    #[tokio::test]
    async fn stored_values_travel_into_the_next_cell() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "done", "cell_id": 1, "stored": {"k": "v"}}),
            json!({"type": "done", "cell_id": 2}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        assert!(driver.exec("one()").await.success);
        assert!(driver.exec("two()").await.success);
        drop(driver);
        assert_eq!(host.outbound[1]["type"], "execute");
        assert_eq!(host.outbound[1]["stored"], json!({"k": "v"}));
    }

    #[derive(Default)]
    struct MemoryCheckpoints(std::sync::Mutex<CodeModeCheckpoint>);

    #[async_trait::async_trait]
    impl CodeModeCheckpoints for MemoryCheckpoints {
        async fn load(&self) -> Result<CodeModeCheckpoint, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        async fn save(&self, expected: u64, next: &CodeModeCheckpoint) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if state.revision != expected {
                return Err("checkpoint conflict".into());
            }
            *state = next.clone();
            Ok(())
        }
    }

    #[tokio::test]
    async fn explicit_state_and_cell_identity_survive_driver_reconstruction() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut first_host =
            FakeHost::scripted(&[json!({"type": "done", "cell_id": 1, "stored": {"answer": 42}})]);
        let mut first = test_driver(
            &mut first_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints.clone())
        .await
        .unwrap();
        assert!(first.exec("store('answer', 42)").await.success);
        drop(first);
        let mut replacement_host = FakeHost::scripted(&[json!({"type": "done", "cell_id": 2})]);
        let mut replacement = test_driver(
            &mut replacement_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await
        .unwrap();
        let result = replacement.exec("text(load('answer'))").await;
        assert!(result.success, "{}", result.output);
        drop(replacement);
        assert_eq!(
            replacement_host.outbound[0]["stored"],
            json!({"answer": 42})
        );
        assert_eq!(replacement_host.outbound[0]["cell_id"], 2);
    }

    #[tokio::test]
    async fn interrupted_cell_cannot_be_reconstructed_or_replayed() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut first_host = FakeHost::scripted(&[]);
        let mut first = test_driver(
            &mut first_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints.clone())
        .await
        .unwrap();
        assert!(!first.exec("await tools.write({})").await.success);
        drop(first);
        let mut replacement_host = FakeHost::scripted(&[]);
        let result = test_driver(
            &mut replacement_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await;
        assert!(matches!(result, Err(error) if error.contains("reconciliation")));
        assert!(
            replacement_host.outbound.is_empty(),
            "interrupted code must not be resent"
        );
    }

    /// Regression test: yield_time_ms validation used to run only after
    /// persist_cell + send_line had already durably marked active_cell=Some
    /// and started the live cell, tearing it down via fail_host() on an
    /// out-of-range value without ever clearing the checkpoint. That
    /// permanently wedged the run's code mode over a single bad argument —
    /// unlike `interrupted_cell_cannot_be_reconstructed_or_replayed` above,
    /// nothing was ever dispatched to the host here, so reconciliation must
    /// not be required.
    #[tokio::test]
    async fn exec_with_out_of_range_yield_time_ms_does_not_wedge_the_checkpoint() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut host = FakeHost::scripted(&[]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints.clone())
        .await
        .unwrap();

        let outcome = driver
            .exec("// @exec: {\"yield_time_ms\": 999999999}\na()")
            .await;
        assert!(!outcome.success);
        assert!(outcome.output.contains("60000 ms host limit"));
        drop(driver);
        assert!(
            host.outbound.is_empty(),
            "a rejected argument must never reach the host"
        );

        // A fresh driver must restore from the same checkpoint store without
        // being told a cell was interrupted, and must be able to start one.
        let mut fresh_host = FakeHost::scripted(&[json!({"type": "done", "cell_id": 1})]);
        let mut restored = test_driver(
            &mut fresh_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await
        .expect("restore must not require reconciliation for a rejected argument");
        assert!(restored.exec("b()").await.success);
    }

    /// Regression test: a `send_line` failure right after `persist_cell` had
    /// already durably marked `active_cell = Some(cell_id)` used to leave the
    /// checkpoint wedged forever. This is exactly what happens after
    /// `HttpCodeModeTransport::terminate` deletes its remote session: the
    /// next `exec`'s `send_line` fails against the now-deleted session, and
    /// nothing reopens it.
    #[tokio::test]
    async fn exec_rolls_back_the_checkpoint_when_send_line_fails() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut host = FakeHost::scripted(&[]);
        host.fail_next_send = true;
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints.clone())
        .await
        .unwrap();

        let outcome = driver.exec("a()").await;
        assert!(!outcome.success);
        assert!(outcome.output.contains("failed to start code-mode cell"));
        drop(driver);

        // The failed attempt still burned cell_id 1 (next_cell_id advances
        // unconditionally), so the next successful cell is 2.
        let mut fresh_host = FakeHost::scripted(&[json!({"type": "done", "cell_id": 2})]);
        let mut restored = test_driver(
            &mut fresh_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await
        .expect("restore must not require reconciliation after a send_line failure");
        assert!(restored.exec("b()").await.success);
    }

    #[tokio::test]
    async fn stale_reconstructed_session_cannot_start_a_cell() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut first_host = FakeHost::scripted(&[json!({"type": "done", "cell_id": 1})]);
        let mut stale_host = FakeHost::scripted(&[]);
        let mut first = test_driver(
            &mut first_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints.clone())
        .await
        .unwrap();
        let mut stale = test_driver(
            &mut stale_host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await
        .unwrap();
        assert!(first.exec("text('first')").await.success);
        let result = stale.exec("text('stale')").await;
        assert!(
            !result.success && result.output.contains("checkpoint conflict"),
            "{}",
            result.output
        );
        drop(stale);
        assert!(
            stale_host.outbound.is_empty(),
            "a CAS conflict must precede executor I/O"
        );
    }

    #[tokio::test]
    async fn oversized_explicit_state_fails_without_erasing_last_settled_values() {
        let counter = Arc::new(AtomicUsize::new(0));
        let checkpoints = Arc::new(MemoryCheckpoints::default());
        let mut host = FakeHost::scripted(&[
            json!({"type": "done", "cell_id": 1, "stored": {"answer": 42}}),
            json!({"type": "done", "cell_id": 2, "stored": {"huge": "x".repeat(256 * 1024)}}),
            json!({"type": "done", "cell_id": 3}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::ZERO),
            "admitted-run",
        )
        .restore_checkpoints(checkpoints)
        .await
        .unwrap();
        assert!(driver.exec("store('answer', 42)").await.success);
        let oversized = driver.exec("store('huge', 'x'.repeat(256 * 1024))").await;
        assert!(
            !oversized.success && oversized.output.contains("256 KiB"),
            "{}",
            oversized.output
        );
        assert!(driver.exec("text(load('answer'))").await.success);
        drop(driver);
        assert_eq!(host.outbound[2]["stored"], json!({"answer": 42}));
    }

    #[tokio::test]
    async fn sequential_cells_use_distinct_downstream_tool_call_ids() {
        let seen_ids = Arc::new(std::sync::Mutex::new(Vec::new()));
        let registry = Arc::new(
            Tools::builder()
                .tool(RecordingCallIdTool(Arc::clone(&seen_ids)))
                .build()
                .unwrap(),
        );
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
            json!({"type": "tool_call", "cell_id": 2, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 2}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            registry,
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );

        assert!(driver.exec("one()").await.success);
        assert!(driver.exec("two()").await.success);
        assert_eq!(
            *seen_ids.lock().expect("call-id mutex"),
            vec!["code-1-1".to_owned(), "code-2-1".to_owned()]
        );
    }

    #[tokio::test]
    async fn a_policy_denied_call_is_refused_on_the_wire_and_never_executes() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let deny = |name: &str, _input: &Value| -> Result<(), String> {
            Err(format!(
                "{name} is outside the run authority capability set"
            ))
        };
        let mut driver = test_driver(
            &mut host,
            deny,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver.exec("x()").await;
        assert!(outcome.success);
        assert_eq!(counter.load(Ordering::SeqCst), 0, "tool must not execute");
        drop(driver);
        assert_eq!(host.outbound[1]["type"], "tool_result");
        assert_eq!(host.outbound[1]["success"], json!(false));
        assert!(host.outbound[1]["value"]
            .as_str()
            .unwrap()
            .contains("refused by policy"));
    }

    #[tokio::test]
    async fn tool_search_activates_and_the_activation_gate_holds() {
        let counter = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            // Before any search: the deferred tool is refused.
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "mcp__drive__files_search", "input": {}}),
            // The cell searches, activating the tool.
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            // Activated but transport-less: explicit fail-closed error.
            json!({"type": "tool_call", "cell_id": 1, "id": 3,
                   "name": "mcp__drive__files_search", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            dormant_catalog_with_drive(&starts),
            "session-1",
        );
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        let outcome = driver.exec("search()").await;
        assert!(outcome.success);
        assert_eq!(outcome.nested_calls, 3);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        // The activation is visible to the embedder for prompt updates.
        assert_eq!(driver.activated_definitions().len(), 1);
        drop(driver);

        let refusal = &host.outbound[1];
        assert_eq!(refusal["success"], json!(false));
        assert!(refusal["value"]
            .as_str()
            .unwrap()
            .contains("was not activated by tool_search"));

        let search = &host.outbound[2];
        assert_eq!(search["success"], json!(true));
        assert_eq!(
            search["value"]["tools"][0]["name"],
            json!("mcp__drive__files_search")
        );

        let gated = &host.outbound[3];
        assert_eq!(gated["success"], json!(false));
        assert!(gated["value"]
            .as_str()
            .unwrap()
            .contains("has no governed transport"));
    }

    #[tokio::test]
    async fn prompt_inspection_direct_mcp_and_malformed_search_do_not_start_mcp() {
        let counter = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "mcp__drive__files_search", "input": {}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "tool_search", "input": {"unexpected": true}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 3,
                   "name": "tool_search", "input": {"query": "  "}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            dormant_catalog_with_drive(&starts),
            "session-1",
        );

        let definitions = driver.initial_definitions(&[("drive".to_owned(), None)]);
        assert_eq!(definitions.len(), 3);
        assert!(definitions[2]
            .description
            .contains("start only on the first valid, explicitly admitted search"));
        assert!(driver.activated_definitions().is_empty());
        assert_eq!(starts.load(Ordering::SeqCst), 0);

        let outcome = driver.exec("inspect_only()").await;
        assert!(outcome.success, "{}", outcome.output);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unreceipted_search_does_not_start_mcp() {
        let counter = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            tools(&counter),
            dormant_catalog_with_drive(&starts),
            "session-1",
            Arc::new(RecordingReceipts {
                fail: true,
                ..RecordingReceipts::default()
            }),
        );

        let outcome = driver.exec("search_without_evidence()").await;
        assert!(outcome.success, "the host handles the refused tool result");
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_activated_tool_executes_through_its_governed_transport() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "mcp__drive__files_search", "input": {"q": "quarterly"}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            catalog_with_connected_drive(false),
            "session-1",
        );
        let outcome = driver.exec("search()").await;
        assert!(outcome.success, "{}", outcome.output);
        drop(driver);

        let call = &host.outbound[2];
        assert_eq!(call["success"], json!(true));
        assert_eq!(call["value"]["isError"], json!(false));
        assert_eq!(
            call["value"]["content"][0]["text"],
            json!("remote:files_search:quarterly"),
            "the remote name and cell arguments must reach the transport"
        );
    }

    #[tokio::test]
    async fn a_server_reported_tool_failure_is_surfaced_as_a_failed_result() {
        let counter = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(RecordingReceipts::default());
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "mcp__drive__files_search", "input": {"q": "x"}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            tools(&counter),
            catalog_with_connected_drive(true),
            "session-1",
            receipts.clone(),
        );
        let outcome = driver.exec("search()").await;
        assert!(outcome.success, "{}", outcome.output);
        drop(driver);

        let call = &host.outbound[2];
        assert_eq!(call["success"], json!(false));
        assert_eq!(call["value"]["isError"], json!(true));
        let decisions: Vec<String> = receipts
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|receipt| receipt.tool_name == "mcp__drive__files_search")
            .map(|receipt| format!("{:?}", receipt.decision))
            .collect();
        assert_eq!(
            decisions,
            [
                "Admitted".to_owned(),
                "Executed { success: false }".to_owned()
            ],
            "the MCP execution must be admitted then receipted with its real outcome"
        );
    }

    #[tokio::test]
    async fn a_transport_failure_is_receipted_as_unknown_not_executed() {
        let counter = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(RecordingReceipts::default());
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "mcp__drive__files_search", "input": {"q": "x"}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            tools(&counter),
            catalog_with_failing_transport(),
            "session-1",
            receipts.clone(),
        );
        let outcome = driver.exec("search()").await;
        assert!(outcome.success, "{}", outcome.output);
        drop(driver);

        let call = &host.outbound[2];
        assert_eq!(call["success"], json!(false));
        assert_eq!(call["outcome"]["status"], "unknown");
        assert_eq!(call["cleanup"], "unspecified");
        assert!(call["value"]
            .as_str()
            .unwrap()
            .contains("transport failure"));
        let seen = receipts.seen.lock().unwrap();
        let decisions: Vec<String> = seen
            .iter()
            .filter(|receipt| receipt.tool_name == "mcp__drive__files_search")
            .map(|receipt| format!("{:?}", receipt.decision))
            .collect();
        assert_eq!(
            decisions,
            ["Admitted".to_owned(), "TransportFailed".to_owned()],
            "an unknown remote outcome must never be receipted as executed"
        );
        let transport_failure = seen
            .iter()
            .find(|receipt| receipt.decision == DispatchDecision::TransportFailed)
            .unwrap();
        assert_eq!(
            transport_failure.execution_outcome,
            Some(hsm_agent_tools::ToolOutcome::Unknown)
        );
        assert_eq!(
            transport_failure.cleanup,
            Some(hsm_agent_tools::CleanupStatus::Unspecified)
        );
    }

    #[tokio::test]
    async fn policy_denial_precedes_tool_search_and_deferred_mcp_branches() {
        let counter = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(RecordingReceipts::default());
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "tool_search", "input": {"query": "drive"}}),
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "mcp__drive__files_search", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let deny = |name: &str, _input: &Value| -> Result<(), String> {
            Err(format!("{name} is outside the capability set"))
        };
        let mut driver = CodeModeDriver::new(
            &mut host,
            deny,
            tools(&counter),
            dormant_catalog_with_drive(&starts),
            "session-1",
            receipts.clone(),
        );
        let outcome = driver.exec("audit()").await;
        assert!(outcome.success, "{}", outcome.output);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        assert!(driver.activated_definitions().is_empty());
        let seen = receipts.seen.lock().expect("receipts mutex");
        assert_eq!(seen.len(), 2);
        assert!(seen
            .iter()
            .all(|receipt| matches!(receipt.decision, DispatchDecision::RefusedByPolicy { .. })));
    }

    #[tokio::test]
    async fn a_silent_cell_times_out_into_a_wait_handle_then_completes() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        host.pend_when_empty = true;
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver
            .exec("// @exec: {\"yield_time_ms\": 20}\nslow()")
            .await;
        assert!(outcome.success);
        assert_eq!(outcome.running_cell, Some(1));
        assert!(outcome.output.contains("Script running with cell ID 1"));

        // The host later produces the terminal; `wait` picks it up. Carry the
        // parked cell into a fresh driver over the same host (same-module
        // field access), releasing the old transport borrow first.
        let live = driver.live.take();
        drop(driver);
        host.inbound
            .push_back(serde_json::to_vec(&json!({"type": "done", "cell_id": 1})).unwrap());
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        driver.live = live;
        let outcome = driver.wait(r#"{"cell_id":"1"}"#).await;
        assert!(outcome.success, "outcome: {}", outcome.output);
        assert!(outcome.output.starts_with("Script completed"));
        assert_eq!(outcome.running_cell, None);
    }

    #[tokio::test]
    async fn wait_terminate_stops_the_cell_and_tears_down_the_host() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        host.pend_when_empty = true;
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver
            .exec("// @exec: {\"yield_time_ms\": 20}\nspin()")
            .await;
        assert_eq!(outcome.running_cell, Some(1));
        let outcome = driver.wait(r#"{"cell_id":"1","terminate":true}"#).await;
        assert!(outcome.success);
        assert!(outcome.output.contains("was terminated"));
        // The parked cell is gone: waiting on it again reports not-found.
        let outcome = driver.wait(r#"{"cell_id":"1"}"#).await;
        assert!(!outcome.success);
        assert!(outcome.output.contains("was not found"));
        drop(driver);
        assert!(host.terminated, "terminate must reach the transport");
    }

    #[tokio::test]
    async fn wait_terminate_keeps_the_cell_live_when_teardown_is_unconfirmed() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        host.pend_when_empty = true;
        host.terminate_error = Some("executor did not confirm SIGKILL".to_owned());
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver
            .exec("// @exec: {\"yield_time_ms\": 20}\nspin()")
            .await;
        assert_eq!(outcome.running_cell, Some(1));

        let outcome = driver.wait(r#"{"cell_id":"1","terminate":true}"#).await;
        assert!(!outcome.success);
        assert!(outcome
            .output
            .contains("termination could not be confirmed"));
        assert_eq!(
            driver.live.as_ref().map(|live| live.session.cell_id()),
            Some(1)
        );
    }

    #[tokio::test]
    async fn a_foreign_cell_id_fails_the_host_closed() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host =
            FakeHost::scripted(&[json!({"type": "notify", "cell_id": 99, "text": "hijack"})]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver.exec("x()").await;
        assert!(!outcome.success);
        assert!(outcome
            .output
            .contains("returned cell 99 while executing cell 1"));
        assert!(host.terminated, "a poisoned host must be torn down");
    }

    #[tokio::test]
    async fn eof_before_a_terminal_is_a_failure() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver.exec("x()").await;
        assert!(!outcome.success);
        assert!(outcome.output.contains("ended before a result"));
    }

    #[tokio::test]
    async fn exec_refuses_while_a_cell_is_parked() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        host.pend_when_empty = true;
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        assert_eq!(
            driver
                .exec("// @exec: {\"yield_time_ms\": 20}\na()")
                .await
                .running_cell,
            Some(1)
        );
        let outcome = driver.exec("b()").await;
        assert!(!outcome.success);
        assert!(outcome.output.contains("already running"));
    }

    /// Every nested dispatch decision — executed AND refused — must leave an
    /// evidence record, so an operator can see what cell code attempted and
    /// what the governed layer did about it.
    #[tokio::test]
    async fn every_nested_dispatch_decision_is_receipted() {
        let counter = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(RecordingReceipts::default());
        let mut host = FakeHost::scripted(&[
            // Deferred tool before any search: refused, not activated.
            json!({"type": "tool_call", "cell_id": 1, "id": 1,
                   "name": "mcp__drive__files_search", "input": {}}),
            // Activate it.
            json!({"type": "tool_call", "cell_id": 1, "id": 2,
                   "name": "tool_search", "input": {"query": "drive files"}}),
            // Now activated, but the MCP transport is unwired.
            json!({"type": "tool_call", "cell_id": 1, "id": 3,
                   "name": "mcp__drive__files_search", "input": {}}),
            // Allowed and executed.
            json!({"type": "tool_call", "cell_id": 1, "id": 4, "name": "read", "input": {}}),
            // Denied by policy.
            json!({"type": "tool_call", "cell_id": 1, "id": 5, "name": "bash", "input": {}}),
            // Not in the registry at all.
            json!({"type": "tool_call", "cell_id": 1, "id": 6, "name": "nope", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let deny_bash = |name: &str, _input: &Value| -> Result<(), String> {
            if name == "bash" {
                Err("bash is outside the run authority capability set".to_owned())
            } else {
                Ok(())
            }
        };
        let mut driver = CodeModeDriver::new(
            &mut host,
            deny_bash,
            tools(&counter),
            catalog_with_drive(),
            "session-1",
            receipts.clone(),
        );

        let outcome = driver.exec("audit()").await;
        assert!(outcome.success, "{}", outcome.output);
        drop(driver);

        let seen = receipts.seen.lock().unwrap().clone();
        let decisions: Vec<(String, DispatchDecision)> = seen
            .iter()
            .map(|receipt| (receipt.tool_name.clone(), receipt.decision.clone()))
            .collect();
        assert_eq!(
            decisions,
            vec![
                (
                    "mcp__drive__files_search".to_owned(),
                    DispatchDecision::RefusedNotActivated
                ),
                ("tool_search".to_owned(), DispatchDecision::Admitted),
                (
                    "tool_search".to_owned(),
                    DispatchDecision::ToolSearch { success: true }
                ),
                (
                    "mcp__drive__files_search".to_owned(),
                    DispatchDecision::RefusedNoTransport
                ),
                ("read".to_owned(), DispatchDecision::Admitted),
                (
                    "read".to_owned(),
                    DispatchDecision::Executed { success: true }
                ),
                (
                    "bash".to_owned(),
                    DispatchDecision::RefusedByPolicy {
                        decision: hsm_agent_tools::ToolPolicyDecision::deny(
                            "code_mode.nested_call_policy",
                            "nested_tool_denied",
                            "bash is outside the run authority capability set",
                        )
                    }
                ),
                ("nope".to_owned(), DispatchDecision::UnknownTool),
            ]
        );
        // Only the one permitted tool actually ran.
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        // Receipts carry the identity an operator needs to correlate them.
        assert!(seen
            .iter()
            .all(|receipt| receipt.session_id == "session-1" && receipt.cell_id == 1));
        assert_eq!(seen[6].call_id, 5, "the denied call keeps its call id");
        let samples = receipts.latency.lock().unwrap();
        assert_eq!(
            samples.len(),
            1,
            "only the completed tool has a paired span"
        );
        assert_eq!(samples[0].tool_name, "read");
        assert!(samples[0].instrumented_ns >= samples[0].baseline_ns);
    }

    #[tokio::test]
    async fn receipt_persistence_failure_refuses_before_tool_execution() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
            Arc::new(RecordingReceipts {
                fail: true,
                ..RecordingReceipts::default()
            }),
        );
        let outcome = driver.exec("x()").await;
        assert!(outcome.success, "the host handles the refused tool result");
        assert_eq!(counter.load(Ordering::SeqCst), 0);
        assert_eq!(host.outbound[1]["outcome"]["status"], "not_started");
        assert_eq!(host.outbound[1]["cleanup"], "not_required");
    }

    #[tokio::test]
    async fn local_unknown_execution_preserves_typed_result_and_receipt() {
        let receipts = Arc::new(RecordingReceipts::default());
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            Arc::new(Tools::builder().tool(UnknownReadTool).build().unwrap()),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
            receipts.clone(),
        );
        let outcome = driver.exec("x()").await;
        assert!(outcome.success, "the host handles the typed unknown result");
        drop(driver);

        assert_eq!(host.outbound[1]["outcome"]["status"], "unknown");
        assert_eq!(host.outbound[1]["cleanup"], "unspecified");
        let seen = receipts.seen.lock().unwrap();
        let completion = seen
            .iter()
            .find(|receipt| matches!(&receipt.decision, DispatchDecision::Executed { .. }))
            .unwrap();
        assert_eq!(
            completion.execution_outcome,
            Some(hsm_agent_tools::ToolOutcome::Unknown)
        );
        assert_eq!(
            completion.cleanup,
            Some(hsm_agent_tools::CleanupStatus::Unspecified)
        );
    }

    #[tokio::test]
    async fn completion_receipt_failure_surfaces_unknown_instead_of_known_failure() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[
            json!({"type": "tool_call", "cell_id": 1, "id": 1, "name": "read", "input": {}}),
            json!({"type": "done", "cell_id": 1}),
        ]);
        let mut driver = CodeModeDriver::new(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
            Arc::new(RecordingReceipts {
                fail_on: Some(DispatchDecision::Executed { success: true }),
                ..RecordingReceipts::default()
            }),
        );
        let outcome = driver.exec("x()").await;
        assert!(
            outcome.success,
            "the host handles the unresolved tool result"
        );
        drop(driver);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(host.outbound[1]["outcome"]["status"], "unknown");
        assert_eq!(host.outbound[1]["cleanup"], "unspecified");
        assert!(host.outbound[1]["value"]
            .as_str()
            .unwrap()
            .contains("durable completion evidence failed"));
    }

    /// A runaway cell must not blow the model's context: its output is budgeted
    /// before it is ever returned.
    #[tokio::test]
    async fn a_runaway_cells_output_is_truncated_before_reaching_the_model() {
        let counter = Arc::new(AtomicUsize::new(0));
        // Far past the 10k-token (40 KB) budget.
        let flood = "F".repeat(120_000);
        let tail = "FINAL-RESULT";
        let mut host = FakeHost::scripted(&[json!({
            "type": "done",
            "cell_id": 1,
            "content": [{"type": "input_text", "text": format!("{flood}{tail}")}]
        })]);
        let mut driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            McpDiscovery::new(0, Duration::from_secs(1)),
            "session-1",
        );
        let outcome = driver.exec("flood()").await;
        assert!(outcome.success);
        assert!(
            outcome.output.len() < 120_000,
            "output was not budgeted: {} bytes",
            outcome.output.len()
        );
        assert!(outcome.output.contains("truncated output"));
        // The status header survives (it is outside the budget) and so does the
        // cell's FINAL result — truncation takes the middle, not the tail.
        assert!(outcome.output.starts_with("Script completed"));
        assert!(
            outcome.output.ends_with(tail),
            "the final result was truncated away"
        );
    }

    #[tokio::test]
    async fn initial_definitions_stay_compact() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut host = FakeHost::scripted(&[]);
        let driver = test_driver(
            &mut host,
            allow_all,
            tools(&counter),
            catalog_with_drive(),
            "session-1",
        );
        let names: Vec<String> = driver
            .initial_definitions(&[("drive".to_owned(), None)])
            .into_iter()
            .map(|definition| definition.name)
            .collect();
        // The deferred drive tool is NOT in the prompt — only the trio.
        assert_eq!(names, vec!["exec", "wait", "tool_search"]);
    }
}

/// The measurement the ls8 pilot exists to produce (decision 2026-07-25:
/// embedder/library capability plus one flagged company on macOS, explicitly
/// not a general worker backend).
///
/// Phase 6's claim is that deferring MCP tools behind `tool_search` shrinks the
/// model's initial prompt. That claim had never been quantified — the arc was
/// approved on an argument, not a number. This pins it against the real default
/// registry so the pilot has a stated baseline to beat, and so a future slice
/// that re-inflates the prompt surface fails here.
#[cfg(test)]
mod prompt_size_measurement {
    use super::*;
    use crate::tools::{register_all_tools, ToolRegistry};

    fn json_bytes(values: &[serde_json::Value]) -> usize {
        values
            .iter()
            .map(|v| serde_json::to_string(v).map(|s| s.len()).unwrap_or(0))
            .sum()
    }

    #[test]
    fn deferring_tools_shrinks_the_initial_prompt_surface() {
        // Baseline: every registry tool's schema, which is what a tool-calling
        // worker carries in its prompt today.
        let mut registry = ToolRegistry::new();
        register_all_tools(&mut registry);
        let catalog = registry.get_schemas();
        let catalog_bytes = json_bytes(&catalog);

        // Code mode: only exec + wait + tool_search, regardless of how many
        // tools exist behind the search.
        let sources = vec![
            ("sequential-thinking".to_string(), None),
            ("filesystem".to_string(), None),
        ];
        let compact = vec![
            exec_definition(),
            wait_definition(),
            hsm_agent_tools::tool_search::tool_search_definition(&sources),
        ];
        let compact_values: Vec<serde_json::Value> = compact
            .iter()
            .map(|d| serde_json::to_value(d).expect("definition serializes"))
            .collect();
        let compact_bytes = json_bytes(&compact_values);

        let reduction = 100.0 - (compact_bytes as f64 / catalog_bytes as f64 * 100.0);
        println!(
            "prompt surface: catalog {} tools / {} bytes -> code mode {} tools / {} bytes ({:.1}% smaller)",
            catalog.len(),
            catalog_bytes,
            compact.len(),
            compact_bytes,
            reduction
        );

        assert_eq!(compact.len(), 3, "the initial surface is exactly the trio");
        assert!(
            catalog.len() > 40,
            "baseline must be the real catalog, not an empty registry (got {})",
            catalog.len()
        );
        // The pilot is only worth running if the win is large. 80% is well
        // under the measured value and leaves room for catalog growth without
        // making this test brittle.
        assert!(
            reduction > 80.0,
            "expected a material prompt reduction, got {reduction:.1}% \
             (catalog {catalog_bytes} bytes vs compact {compact_bytes} bytes)"
        );
    }
}
