//! Coding worker adapter core (runtime program Phase D, Task 14).
//!
//! Binds the typed worker protocol (`company_os_api::worker_events`, Task 13)
//! to Company OS run authority. An external coding worker is granted a
//! *capability-scoped, one-time run authority* — bound to the exact
//! company/task/run/attempt identity, a fixed capability set, and an expiry —
//! never ambient Company OS credentials. The adapter drives the worker's frame
//! stream through the API-owned [`WorkerRunOrchestrator`] (ordering, gap/duplicate/
//! after-terminal rejection, single terminal) and re-enters the ToolRegistry
//! for every `ToolRequest` via a [`ToolReentry`] seam, with reconnect
//! idempotency: a retransmitted `ToolRequest` returns the persisted result
//! frame verbatim instead of executing the tool a second time.
//!
//! ## Scope (this arc)
//!
//! This is the pure, deterministic core: run-authority minting/verification and
//! the reconnect-idempotent, bounded, deadline-enforced session. It has no I/O
//! of its own — the caller injects the current time (so tests are
//! deterministic) and a [`ToolReentry`] implementation.
//!
//! The run-admission pre-flight ([`admit_run`]) composes the operator kill
//! switches ([`super::worker_kill_switch`]) with run-authority minting: a run
//! either refuses (a kill scope tripped, named) or is granted a one-time
//! authority. Kill switches (bead item) are done; the switch check lives there.
//!
//! The NDJSON worker-process spawn with executable/env allowlists, the
//! `http_worker` backend branch that wires a session to a real
//! `register_rlm_bridge_capability` re-entry with `agent_file_leases` /
//! `agent_channel` receipts, and redacted tool-traffic receipts are now
//! implemented in [`super::coding_worker_runtime`] on top of this module's
//! [`admit_run`] / [`AdapterSession`] seam (bead
//! `hsm-typed-worker-external-lane-5dq`). The [`ToolReentry`] trait is the
//! seam that implementation drives against.

use std::collections::{BTreeSet, HashMap};

use company_os_api::orchestration::WorkerRunOrchestrator;
use company_os_api::worker_events::{
    FrameIdentity, SequencedFrame, StreamError, TerminalOutcome, WorkerFrame,
};
use company_os_api::worker_lane::WorkerLane;

/// Why a run authority refused a request. All refusals are total.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorityError {
    /// Presented one-time token did not match the minted authority.
    TokenMismatch,
    /// Presented identity did not match the authority's bound identity.
    IdentityMismatch,
    /// The authority's expiry has passed.
    Expired,
    /// The requested tool is outside the authority's capability set.
    ToolNotPermitted { tool: String },
}

impl std::fmt::Display for AuthorityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TokenMismatch => write!(f, "run authority token mismatch"),
            Self::IdentityMismatch => write!(f, "run authority identity mismatch"),
            Self::Expired => write!(f, "run authority expired"),
            Self::ToolNotPermitted { tool } => {
                write!(
                    f,
                    "tool {tool:?} is outside the run authority capability set"
                )
            }
        }
    }
}

impl std::error::Error for AuthorityError {}

/// Capability-scoped, one-time authority for a single external worker run
/// attempt. Bound to the exact frame identity; the worker presents `token`
/// once at session establishment and may only invoke tools named in
/// `capabilities`, and only before `expires_at_epoch_ms`.
#[derive(Clone, Debug)]
pub struct RunAuthority {
    identity: FrameIdentity,
    agent_id: String,
    capabilities: BTreeSet<String>,
    expires_at_epoch_ms: u64,
    token: String,
}

impl RunAuthority {
    /// Mints a fresh authority. `token` is an opaque one-time secret the caller
    /// generates (a UUID in production); it is threaded in rather than minted
    /// here so this core stays deterministic and I/O-free.
    pub fn mint(
        identity: FrameIdentity,
        agent_id: impl Into<String>,
        capabilities: impl IntoIterator<Item = String>,
        token: impl Into<String>,
        now_epoch_ms: u64,
        ttl_ms: u64,
    ) -> Self {
        Self {
            identity,
            agent_id: agent_id.into(),
            capabilities: capabilities.into_iter().collect(),
            expires_at_epoch_ms: now_epoch_ms.saturating_add(ttl_ms),
            token: token.into(),
        }
    }

    /// Verifies a worker's presented credentials at session establishment:
    /// exact token, exact identity, not expired. Capability scope is checked
    /// per tool by [`RunAuthority::authorize_tool`].
    ///
    /// # Errors
    ///
    /// Returns the first failing check (token, identity, then expiry).
    pub fn verify(
        &self,
        presented_token: &str,
        presented_identity: &FrameIdentity,
        now_epoch_ms: u64,
    ) -> Result<(), AuthorityError> {
        if presented_token != self.token {
            return Err(AuthorityError::TokenMismatch);
        }
        if presented_identity != &self.identity {
            return Err(AuthorityError::IdentityMismatch);
        }
        if now_epoch_ms > self.expires_at_epoch_ms {
            return Err(AuthorityError::Expired);
        }
        Ok(())
    }

    /// Authorizes one tool invocation: not expired, and the tool is in the
    /// capability set. Identity is enforced by the stream validator, so this is
    /// the per-tool scope + freshness gate only.
    ///
    /// # Errors
    ///
    /// [`AuthorityError::Expired`] or [`AuthorityError::ToolNotPermitted`].
    pub fn authorize_tool(&self, tool_name: &str, now_epoch_ms: u64) -> Result<(), AuthorityError> {
        if now_epoch_ms > self.expires_at_epoch_ms {
            return Err(AuthorityError::Expired);
        }
        if !self.capabilities.contains(tool_name) {
            return Err(AuthorityError::ToolNotPermitted {
                tool: tool_name.to_owned(),
            });
        }
        Ok(())
    }

    #[must_use]
    pub fn identity(&self) -> &FrameIdentity {
        &self.identity
    }

    #[must_use]
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    #[must_use]
    pub fn expires_at_epoch_ms(&self) -> u64 {
        self.expires_at_epoch_ms
    }

    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    #[must_use]
    pub fn capabilities(&self) -> &BTreeSet<String> {
        &self.capabilities
    }
}

/// Why a run was refused admission before it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    /// An operator kill switch disabled this run's scope.
    Killed {
        scope: super::worker_kill_switch::KillScope,
    },
}

impl std::fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Killed { scope } => {
                write!(
                    f,
                    "run refused: kill switch active at {} scope",
                    scope.as_str()
                )
            }
        }
    }
}

impl std::error::Error for AdmissionError {}

/// Run-admission pre-flight the `http_worker` coding-worker branch calls before
/// a run starts. It composes two decisions the bead requires be made together:
///
/// 1. **Kill switches first.** If any operator scope (global/company/adapter/
///    version/run) disables this run, it is refused BEFORE any authority is
///    minted — a killed lane must not hand out even a scoped token. The refusal
///    names the scope so the receipt says why.
/// 2. **Otherwise, mint one-time authority.** A [`RunAuthority`] bound to the
///    exact identity, the requested capability set, and a TTL — never ambient
///    credentials. `token` is the caller's one-time secret (a UUID in
///    production); `now_epoch_ms` is injected so the decision is deterministic.
///
/// # Errors
///
/// [`AdmissionError::Killed`] when a kill scope is active.
pub fn admit_run(
    switches: &super::worker_kill_switch::WorkerKillSwitches,
    identity: FrameIdentity,
    adapter: &str,
    version: Option<&str>,
    agent_id: impl Into<String>,
    capabilities: impl IntoIterator<Item = String>,
    token: impl Into<String>,
    now_epoch_ms: u64,
    ttl_ms: u64,
) -> Result<RunAuthority, AdmissionError> {
    use super::worker_kill_switch::{KillDecision, WorkerRunIdentity};
    let decision = switches.evaluate(WorkerRunIdentity {
        company_id: identity.company_id,
        adapter,
        version,
        run_id: identity.run_id,
    });
    if let KillDecision::Killed { scope } = decision {
        return Err(AdmissionError::Killed { scope });
    }
    Ok(RunAuthority::mint(
        identity,
        agent_id,
        capabilities,
        token,
        now_epoch_ms,
        ttl_ms,
    ))
}

/// Volume bounds for one run's inbound frame stream. Retransmitted (reconnect)
/// frames do NOT count toward these — only frames the validator accepts as new.
#[derive(Clone, Copy, Debug)]
pub struct StreamBounds {
    pub max_frames: u64,
    pub max_total_bytes: u64,
}

impl Default for StreamBounds {
    fn default() -> Self {
        Self {
            max_frames: 100_000,
            max_total_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Result of re-entering the ToolRegistry for one tool request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolReentryOutcome {
    pub status: String,
    pub output: serde_json::Value,
}

/// The seam every `ToolRequest` re-enters. Production implementations route
/// through `rlm_tools_bridge::call_rlm_tool` (the io9 governed ToolRegistry
/// choke point); tests use a fake. Implementations need NOT be idempotent per
/// `tool_call_id` — the adapter itself guarantees at-most-once execution per
/// `tool_call_id` (reconnect idempotency), so `reenter` is called at most once
/// for each distinct call id.
#[async_trait::async_trait]
pub trait ToolReentry: Send + Sync {
    async fn reenter(
        &self,
        identity: &FrameIdentity,
        tool_call_id: &str,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> ToolReentryOutcome;
}

/// Why the adapter rejected an inbound frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdapterError {
    /// The protocol validator rejected the frame (ordering, identity, gap,
    /// conflicting duplicate, after-terminal, duplicate terminal).
    Stream(StreamError),
    /// A stream volume bound was exceeded.
    Bounds { what: &'static str, limit: u64 },
    /// The run authority refused a tool invocation.
    Authority(AuthorityError),
    /// A later frame reused a tool-call id with different request content.
    ConflictingToolCallId { tool_call_id: String },
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stream(error) => write!(f, "worker stream rejected: {error:?}"),
            Self::Bounds { what, limit } => {
                write!(f, "worker stream exceeded {what} bound of {limit}")
            }
            Self::Authority(error) => write!(f, "{error}"),
            Self::ConflictingToolCallId { tool_call_id } => write!(
                f,
                "worker reused tool-call id {tool_call_id:?} with conflicting request content"
            ),
        }
    }
}

impl std::error::Error for AdapterError {}

/// Approximate on-wire cost of a frame's variable-length payload, for bound
/// accounting. Fixed-shape control frames cost a small constant.
fn frame_cost(frame: &WorkerFrame) -> u64 {
    let variable = match frame {
        WorkerFrame::TextDelta { text } | WorkerFrame::ThinkingDelta { text } => text.len(),
        WorkerFrame::ToolInputDelta { partial_json, .. } => partial_json.len(),
        WorkerFrame::ToolRequest { arguments, .. } => arguments.to_string().len(),
        WorkerFrame::ToolResult { output, .. } => output.to_string().len(),
        WorkerFrame::Compaction { summary_ref } => summary_ref.len(),
        WorkerFrame::Usage {
            usage_id, source, ..
        } => usage_id.len() + source.len(),
        WorkerFrame::Terminal { detail, .. } => detail.as_ref().map_or(0, String::len),
        _ => 0,
    };
    // Small floor so a flood of empty control frames still hits max_frames /
    // max_total_bytes rather than being free.
    variable as u64 + 32
}

/// Drives one external worker run attempt: validated ordered frames in,
/// adapter-authored frames (tool results, terminal) out. Owns the run
/// authority, the protocol validator, the reconnect-idempotency cache, and the
/// bound counters.
pub struct AdapterSession<R: ToolReentry> {
    authority: RunAuthority,
    orchestrator: WorkerRunOrchestrator,
    reentry: R,
    bounds: StreamBounds,
    /// Emitted tool-result frames keyed by `tool_call_id`, so a reconnect
    /// replay returns the persisted frame verbatim without re-executing.
    results: HashMap<String, CachedToolResult>,
    /// Next inbound sequence we have not yet counted toward bounds; mirrors the
    /// validator's notion of "new" so retransmits are not double-counted.
    expected_new: u64,
    frames_seen: u64,
    bytes_seen: u64,
    /// Independent sequence space for adapter-authored outbound frames.
    outbound_sequence: u64,
}

struct CachedToolResult {
    tool_name: String,
    arguments: serde_json::Value,
    frame: SequencedFrame,
}

impl<R: ToolReentry> AdapterSession<R> {
    #[must_use]
    pub fn new(authority: RunAuthority, reentry: R, bounds: StreamBounds) -> Self {
        Self::new_with_lane(authority, reentry, bounds, WorkerLane::Full)
    }

    /// Construct a production session with its Company OS lane policy bound to
    /// the API-owned worker orchestrator.
    #[must_use]
    pub fn new_with_lane(
        authority: RunAuthority,
        reentry: R,
        bounds: StreamBounds,
        lane: WorkerLane,
    ) -> Self {
        let orchestrator = WorkerRunOrchestrator::new(authority.identity().clone(), lane);
        Self {
            authority,
            orchestrator,
            reentry,
            bounds,
            results: HashMap::new(),
            expected_new: 0,
            frames_seen: 0,
            bytes_seen: 0,
            outbound_sequence: 0,
        }
    }

    /// Ingests one inbound frame and returns any adapter-authored frames it
    /// produces (a `ToolResult` for a `ToolRequest`; empty otherwise).
    ///
    /// Guarantees: ordering/identity/terminal rules via the validator; bound
    /// enforcement on new frames only; at-most-once tool execution per
    /// `tool_call_id` (a retransmitted `ToolRequest` returns the persisted
    /// result frame verbatim — reconnect idempotency); and capability + expiry
    /// gating of every tool execution.
    ///
    /// # Errors
    ///
    /// [`AdapterError`] on a rejected frame, exceeded bound, or refused tool.
    pub async fn ingest(
        &mut self,
        now_epoch_ms: u64,
        frame: SequencedFrame,
    ) -> Result<Vec<SequencedFrame>, AdapterError> {
        let is_new = frame.sequence == self.expected_new;
        if let WorkerFrame::Hello { protocol_major, .. } = &frame.frame {
            WorkerRunOrchestrator::negotiate(*protocol_major).map_err(AdapterError::Stream)?;
        }

        // Ordering / identity / gap / duplicate / terminal enforcement. An exact
        // retransmit of an already-accepted frame is idempotent here.
        self.orchestrator
            .accept(frame.clone())
            .map_err(AdapterError::Stream)?;

        if is_new {
            // Advance the expected-sequence counter as soon as the orchestrator
            // has consumed this frame, before any bound check can return early.
            // Otherwise a Bounds error leaves `expected_new` behind the
            // orchestrator's actual position, so the next frame no longer
            // satisfies `is_new` and silently skips bound accounting entirely.
            self.expected_new += 1;
            self.frames_seen += 1;
            self.bytes_seen = self.bytes_seen.saturating_add(frame_cost(&frame.frame));
            if self.frames_seen > self.bounds.max_frames {
                return Err(AdapterError::Bounds {
                    what: "frames",
                    limit: self.bounds.max_frames,
                });
            }
            if self.bytes_seen > self.bounds.max_total_bytes {
                return Err(AdapterError::Bounds {
                    what: "bytes",
                    limit: self.bounds.max_total_bytes,
                });
            }
        }

        match &frame.frame {
            WorkerFrame::ToolRequest {
                tool_call_id,
                tool_name,
                arguments,
            } => {
                // Reconnect idempotency: a replayed request returns the exact
                // outbound frame already produced, with no second execution.
                if let Some(cached) = self.results.get(tool_call_id) {
                    if cached.tool_name != *tool_name || cached.arguments != *arguments {
                        return Err(AdapterError::ConflictingToolCallId {
                            tool_call_id: tool_call_id.clone(),
                        });
                    }
                    return Ok(vec![cached.frame.clone()]);
                }
                self.authority
                    .authorize_tool(tool_name, now_epoch_ms)
                    .map_err(AdapterError::Authority)?;
                let outcome = self
                    .reentry
                    .reenter(
                        self.authority.identity(),
                        tool_call_id,
                        tool_name,
                        arguments,
                    )
                    .await;
                let result = self.emit(WorkerFrame::ToolResult {
                    tool_call_id: tool_call_id.clone(),
                    status: outcome.status,
                    output: outcome.output,
                });
                self.results.insert(
                    tool_call_id.clone(),
                    CachedToolResult {
                        tool_name: tool_name.clone(),
                        arguments: arguments.clone(),
                        frame: result.clone(),
                    },
                );
                Ok(vec![result])
            }
            _ => Ok(Vec::new()),
        }
    }

    /// Closes the stream: the terminal outcome, or [`StreamError::EofBeforeTerminal`]
    /// if the worker stream ended without a terminal frame.
    ///
    /// # Errors
    ///
    /// [`StreamError`] when no terminal frame was seen.
    pub fn finish(&self) -> Result<TerminalOutcome, StreamError> {
        self.orchestrator.finish()
    }

    /// Number of tool executions performed (cache misses), for evidence.
    #[must_use]
    pub fn executed_tool_calls(&self) -> usize {
        self.results.len()
    }

    /// Authors a [`WorkerFrame::Steer`] carrying operator guidance into a run
    /// that is already executing.
    ///
    /// It rides the adapter's own outbound sequence, the same space tool
    /// results use, so injecting guidance never perturbs the worker's inbound
    /// numbering and cannot manufacture a sequence gap.
    pub fn emit_steer(&mut self, text: impl Into<String>) -> SequencedFrame {
        self.emit(WorkerFrame::Steer { text: text.into() })
    }

    /// The run authority this session enforces (e.g. for the transport-level
    /// handshake verification the runtime performs before accepting frames).
    #[must_use]
    pub fn authority(&self) -> &RunAuthority {
        &self.authority
    }

    /// Returns whether `frame` is the next previously unseen inbound frame.
    /// Callers may sample this before [`Self::ingest`] and project progress
    /// only after ingestion succeeds, avoiding duplicate runtime events for
    /// exact reconnect retransmits.
    #[must_use]
    pub fn is_next_new_frame(&self, frame: &SequencedFrame) -> bool {
        frame.sequence == self.expected_new
    }

    fn emit(&mut self, frame: WorkerFrame) -> SequencedFrame {
        let sequence = self.outbound_sequence;
        self.outbound_sequence += 1;
        SequencedFrame {
            identity: self.authority.identity().clone(),
            sequence,
            frame,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn identity() -> FrameIdentity {
        FrameIdentity {
            company_id: Uuid::from_u128(1),
            task_id: Some(Uuid::from_u128(2)),
            run_id: Uuid::from_u128(3),
            attempt_id: Uuid::from_u128(4),
        }
    }

    fn authority(now_ms: u64, ttl_ms: u64) -> RunAuthority {
        RunAuthority::mint(
            identity(),
            "coder-1",
            ["edit".to_owned(), "write".to_owned(), "read".to_owned()],
            "one-time-token",
            now_ms,
            ttl_ms,
        )
    }

    #[test]
    fn admit_run_mints_authority_when_no_kill_switch_is_set() {
        let switches = super::super::worker_kill_switch::WorkerKillSwitches::default();
        let authority = admit_run(
            &switches,
            identity(),
            "coding_worker",
            Some("v1"),
            "coder-1",
            ["edit".to_owned()],
            "tok",
            1_000,
            5_000,
        )
        .expect("clean run is admitted");
        // The minted authority is bound to the exact identity and TTL.
        assert_eq!(authority.identity(), &identity());
        assert_eq!(authority.expires_at_epoch_ms(), 6_000);
        assert!(authority.verify("tok", &identity(), 1_000).is_ok());
    }

    #[test]
    fn admit_run_refuses_before_minting_when_a_kill_scope_is_active() {
        use super::super::worker_kill_switch::KillScope;
        // Company scope disables this run; no authority may be minted.
        let switches = super::super::worker_kill_switch::WorkerKillSwitches::builder()
            .company(Uuid::from_u128(1))
            .build();
        let error = admit_run(
            &switches,
            identity(),
            "coding_worker",
            None,
            "coder-1",
            ["edit".to_owned()],
            "tok",
            1_000,
            5_000,
        )
        .unwrap_err();
        assert_eq!(
            error,
            AdmissionError::Killed {
                scope: KillScope::Company(Uuid::from_u128(1))
            }
        );

        // A run the switch does not name is still admitted (adapter differs).
        let adapter_switch = super::super::worker_kill_switch::WorkerKillSwitches::builder()
            .adapter("some_other_lane")
            .build();
        assert!(admit_run(
            &adapter_switch,
            identity(),
            "coding_worker",
            None,
            "coder-1",
            ["edit".to_owned()],
            "tok",
            1_000,
            5_000,
        )
        .is_ok());
    }

    /// Counts executions and echoes a deterministic result.
    struct CountingReentry {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ToolReentry for CountingReentry {
        async fn reenter(
            &self,
            _identity: &FrameIdentity,
            tool_call_id: &str,
            tool_name: &str,
            _arguments: &serde_json::Value,
        ) -> ToolReentryOutcome {
            self.calls.fetch_add(1, Ordering::SeqCst);
            ToolReentryOutcome {
                status: "ok".to_owned(),
                output: json!({ "tool": tool_name, "call": tool_call_id }),
            }
        }
    }

    fn seq(sequence: u64, frame: WorkerFrame) -> SequencedFrame {
        SequencedFrame {
            identity: identity(),
            sequence,
            frame,
        }
    }

    fn tool_request(sequence: u64, id: &str, name: &str) -> SequencedFrame {
        seq(
            sequence,
            WorkerFrame::ToolRequest {
                tool_call_id: id.to_owned(),
                tool_name: name.to_owned(),
                arguments: json!({ "x": 1 }),
            },
        )
    }

    #[test]
    fn verify_rejects_bad_token_identity_and_expiry() {
        let auth = authority(1_000, 5_000);
        assert_eq!(
            auth.verify("wrong", &identity(), 1_000),
            Err(AuthorityError::TokenMismatch)
        );
        let mut other = identity();
        other.run_id = Uuid::from_u128(99);
        assert_eq!(
            auth.verify("one-time-token", &other, 1_000),
            Err(AuthorityError::IdentityMismatch)
        );
        assert_eq!(
            auth.verify("one-time-token", &identity(), 6_001),
            Err(AuthorityError::Expired)
        );
        assert!(auth.verify("one-time-token", &identity(), 1_000).is_ok());
    }

    #[test]
    fn authorize_tool_enforces_capability_and_expiry() {
        let auth = authority(0, 1_000);
        assert!(auth.authorize_tool("edit", 500).is_ok());
        assert_eq!(
            auth.authorize_tool("bash", 500),
            Err(AuthorityError::ToolNotPermitted {
                tool: "bash".to_owned()
            })
        );
        assert_eq!(
            auth.authorize_tool("edit", 2_000),
            Err(AuthorityError::Expired)
        );
    }

    #[tokio::test]
    async fn each_tool_request_re_enters_the_registry_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let reentry = CountingReentry {
            calls: calls.clone(),
        };
        let mut session =
            AdapterSession::new(authority(0, 10_000), reentry, StreamBounds::default());

        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        session
            .ingest(1, seq(1, WorkerFrame::RunStart {}))
            .await
            .unwrap();
        let out = session
            .ingest(1, tool_request(2, "call-a", "edit"))
            .await
            .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(out.len(), 1);
        assert!(matches!(
            out[0].frame,
            WorkerFrame::ToolResult { ref status, .. } if status == "ok"
        ));
    }

    #[tokio::test]
    async fn reconnect_replay_returns_cached_result_without_re_executing() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: calls.clone(),
            },
            StreamBounds::default(),
        );

        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        session
            .ingest(1, seq(1, WorkerFrame::RunStart {}))
            .await
            .unwrap();
        let first = session
            .ingest(1, tool_request(2, "call-a", "edit"))
            .await
            .unwrap();

        // Worker reconnects and replays every frame it already sent.
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        session
            .ingest(1, seq(1, WorkerFrame::RunStart {}))
            .await
            .unwrap();
        let replay = session
            .ingest(1, tool_request(2, "call-a", "edit"))
            .await
            .unwrap();

        // Executed exactly once; the replay returns the identical outbound frame.
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(session.executed_tool_calls(), 1);
        assert_eq!(first, replay);
    }

    #[tokio::test]
    async fn a_new_frame_cannot_reuse_a_tool_call_id_for_different_content() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: calls.clone(),
            },
            StreamBounds::default(),
        );
        session
            .ingest(1, seq(0, WorkerFrame::RunStart {}))
            .await
            .unwrap();
        session
            .ingest(1, tool_request(1, "call-a", "edit"))
            .await
            .unwrap();

        let error = session
            .ingest(1, tool_request(2, "call-a", "read"))
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AdapterError::ConflictingToolCallId { ref tool_call_id }
                if tool_call_id == "call-a"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn hello_rejects_an_incompatible_protocol_major() {
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            StreamBounds::default(),
        );
        let error = session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 99,
                        capabilities: Vec::new(),
                    },
                ),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AdapterError::Stream(StreamError::ProtocolMajorMismatch { offered: 99 })
        ));
    }

    #[tokio::test]
    async fn a_conflicting_duplicate_frame_is_rejected() {
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            StreamBounds::default(),
        );
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        // Same sequence 0 with different content — a conflicting duplicate.
        let err = session
            .ingest(1, seq(0, WorkerFrame::RunStart {}))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Stream(StreamError::ConflictingDuplicate { sequence: 0 })
        ));
    }

    #[tokio::test]
    async fn a_sequence_gap_is_rejected() {
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            StreamBounds::default(),
        );
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        let err = session
            .ingest(1, seq(5, WorkerFrame::RunStart {}))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Stream(StreamError::SequenceGap {
                expected: 1,
                got: 5
            })
        ));
    }

    #[tokio::test]
    async fn a_disallowed_tool_is_refused_and_not_executed() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: calls.clone(),
            },
            StreamBounds::default(),
        );
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        let err = session
            .ingest(1, tool_request(1, "call-a", "bash"))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Authority(AuthorityError::ToolNotPermitted { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_tool_request_past_the_deadline_is_refused() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut session = AdapterSession::new(
            authority(0, 1_000),
            CountingReentry {
                calls: calls.clone(),
            },
            StreamBounds::default(),
        );
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        let err = session
            .ingest(5_000, tool_request(1, "call-a", "edit"))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Authority(AuthorityError::Expired)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_frame_count_bound_is_enforced_on_new_frames_only() {
        let bounds = StreamBounds {
            max_frames: 2,
            max_total_bytes: u64::MAX,
        };
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            bounds,
        );
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        session
            .ingest(1, seq(1, WorkerFrame::Heartbeat {}))
            .await
            .unwrap();
        // A retransmit of seq 0 must NOT count toward the bound.
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::Hello {
                        protocol_major: 1,
                        capabilities: vec![],
                    },
                ),
            )
            .await
            .unwrap();
        // The third NEW frame trips the bound.
        let err = session
            .ingest(1, seq(2, WorkerFrame::Heartbeat {}))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Bounds {
                what: "frames",
                limit: 2
            }
        ));
    }

    #[tokio::test]
    async fn the_byte_bound_is_enforced() {
        let bounds = StreamBounds {
            max_frames: u64::MAX,
            max_total_bytes: 40,
        };
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            bounds,
        );
        // Each frame costs len(text)+32. Frame 0 ("hello", cost 37) fits under
        // 40; frame 1 ("world!!!", cost 40) brings the cumulative total to 77,
        // which trips the byte bound on the second new frame.
        session
            .ingest(
                1,
                seq(
                    0,
                    WorkerFrame::TextDelta {
                        text: "hello".to_owned(),
                    },
                ),
            )
            .await
            .unwrap();
        let err = session
            .ingest(
                1,
                seq(
                    1,
                    WorkerFrame::TextDelta {
                        text: "world!!!".to_owned(),
                    },
                ),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdapterError::Bounds {
                what: "bytes",
                limit: 40
            }
        ));
    }

    #[tokio::test]
    async fn finish_reports_the_terminal_outcome() {
        let mut session = AdapterSession::new(
            authority(0, 10_000),
            CountingReentry {
                calls: Arc::new(AtomicUsize::new(0)),
            },
            StreamBounds::default(),
        );
        session
            .ingest(1, seq(0, WorkerFrame::RunStart {}))
            .await
            .unwrap();
        assert_eq!(session.finish(), Err(StreamError::EofBeforeTerminal));
        session
            .ingest(
                1,
                seq(
                    1,
                    WorkerFrame::Terminal {
                        outcome: TerminalOutcome::Succeeded,
                        detail: None,
                    },
                ),
            )
            .await
            .unwrap();
        assert_eq!(session.finish(), Ok(TerminalOutcome::Succeeded));
    }
}
