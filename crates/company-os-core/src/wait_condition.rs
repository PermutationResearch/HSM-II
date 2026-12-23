//! Deferrable sensor steps: the decision core for parking a run on a predicate
//! and deciding when it may resume.
//!
//! Bead: `hsm-airflow-primitives-nwy.1`.
//!
//! # What this module is and is not
//!
//! This is the pure decision layer: given a wait condition, the verdict of one
//! predicate evaluation, and the clock, decide whether the run resumes, waits
//! longer, expires, or is abandoned. It performs no I/O, evaluates no
//! predicates, and writes no state.
//!
//! The effects those decisions imply live in `company_os::wait_poller` — the
//! `run_wait_conditions` table (migration `20260731110000`), the `deferred` run
//! status, slot release, the poller loop, and the park/resume event writes.
//! Keeping them apart is what lets every rule above be tested without a
//! database, and every effect below be tested against a real one.
//!
//! # Why a parked run cannot be `waiting`
//!
//! `agent_runs.status = 'waiting'` looks like a pause and is not one. It is a
//! **terminal handoff** meaning "no live owner continuation":
//! `classify_rlm_terminal` returns it beside `success` and `error`,
//! `settle_rlm_worker_run` routes it through terminal settlement, and the task
//! telemetry path stamps `finished_at` for `waiting | success | error`.
//!
//! Parking a resumable run as `waiting` would stamp `finished_at` on live work
//! and push it through the terminal settlement path that `hsm-th1.7.1` and
//! `hsm-th1.7.4` exist to protect. A parked run therefore needs its own
//! explicitly non-terminal status, [`DEFERRED_RUN_STATUS`].
//!
//! # The two invariants worth stating
//!
//! 1. **A superseded run never resumes.** Every decision is guarded by a
//!    generation match. If the run's generation advanced while the condition
//!    slept, the condition is abandoned — it cannot re-admit work that a newer
//!    generation already owns. This is what makes resume exactly-once across a
//!    crash between park and resume.
//! 2. **A deadline is mandatory and bounded.** A sensor with no deadline is a
//!    hang with extra steps, so [`WaitCondition::new`] refuses to build one.

use serde::{Deserialize, Serialize};

/// The non-terminal run status a parked run occupies.
///
/// Distinct from `waiting` on purpose; see the module docs.
pub const DEFERRED_RUN_STATUS: &str = "deferred";

/// `error_code` recorded when a wait condition passes its deadline. Distinct so
/// a timed-out sensor is never confused with a failed step.
pub const WAIT_DEADLINE_EXPIRED_CODE: &str = "wait_deadline_expired";

/// `error_code` recorded when a condition is abandoned because its run moved on.
pub const WAIT_GENERATION_SUPERSEDED_CODE: &str = "wait_generation_superseded";

/// Info code recorded when an operator hold reaches its deadline and the run
/// auto-resumes instead of failing. A hold is a pause, not a delayed kill.
pub const WAIT_OPERATOR_HOLD_EXPIRED_CODE: &str = "operator_hold_expired";

/// Upper bound on serialized predicate arguments. Bounded input is a
/// precondition for bounded evaluation.
pub const MAX_PREDICATE_ARGS_BYTES: usize = 4 * 1024;

/// Longest a run may stay parked. A deadline beyond this is refused rather than
/// silently clamped, so an author cannot park work indefinitely by accident.
pub const MAX_WAIT_DEADLINE_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

// ── Predicates ───────────────────────────────────────────────────────────────

/// The predicate kinds a sensor may wait on. A closed set: an unknown kind
/// fails closed rather than defaulting to "satisfied".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitPredicateKind {
    /// A task or bead reaches one of a set of states.
    TaskReachesState,
    /// A bounded external HTTP probe returns an expected shape.
    HttpProbe,
    /// A file or artifact exists in the run's workspace.
    WorkspaceArtifact,
    /// A human approval record exists.
    HumanApproval,
    /// An operator has released a hold they placed on the run. The release is
    /// recorded on the condition's own `args` (never as a run event — an event
    /// would advance the run generation and abandon the very condition it
    /// tries to release).
    OperatorRelease,
}

impl WaitPredicateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WaitPredicateKind::TaskReachesState => "task_reaches_state",
            WaitPredicateKind::HttpProbe => "http_probe",
            WaitPredicateKind::WorkspaceArtifact => "workspace_artifact",
            WaitPredicateKind::HumanApproval => "human_approval",
            WaitPredicateKind::OperatorRelease => "operator_release",
        }
    }

    /// Parse a wire name. Unknown names return `None` so the caller fails
    /// closed instead of treating an unrecognised predicate as satisfiable.
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "task_reaches_state" => Some(WaitPredicateKind::TaskReachesState),
            "http_probe" => Some(WaitPredicateKind::HttpProbe),
            "workspace_artifact" => Some(WaitPredicateKind::WorkspaceArtifact),
            "human_approval" => Some(WaitPredicateKind::HumanApproval),
            "operator_release" => Some(WaitPredicateKind::OperatorRelease),
            _ => None,
        }
    }
}

/// One evaluation's result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum PredicateVerdict {
    /// The condition holds; the run may resume.
    Satisfied,
    /// The condition does not hold yet.
    Pending,
    /// The evaluation itself failed — timeout, oversized output, panic,
    /// unknown predicate. Retried under backoff; never resumes the run and
    /// never kills the poller.
    EvaluationFailed { reason: String },
}

// ── Schedule ─────────────────────────────────────────────────────────────────

/// Re-evaluation backoff. Same shape as the retry backoff in
/// [`crate::step_policy`], kept separate because the two are tuned
/// independently: a sensor polls, a retry re-executes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaitSchedule {
    pub initial_backoff_ms: i64,
    pub max_backoff_ms: i64,
    pub backoff_multiplier: f64,
}

impl Default for WaitSchedule {
    fn default() -> Self {
        Self {
            initial_backoff_ms: 5_000,
            max_backoff_ms: 300_000,
            backoff_multiplier: 2.0,
        }
    }
}

impl WaitSchedule {
    /// Delay before evaluation number `evaluation` (1-based).
    ///
    /// The first evaluation happens immediately at park time; each subsequent
    /// one backs off, capped. Saturating and clamped so a hostile multiplier
    /// or a huge evaluation count cannot produce a tiny or negative wait.
    pub fn backoff_for(&self, evaluation: u32) -> i64 {
        if evaluation <= 1 {
            return 0;
        }
        let initial = self.initial_backoff_ms.max(0);
        let cap = self.max_backoff_ms.max(initial);
        let multiplier = self.backoff_multiplier.max(1.0);
        let mut backoff = initial as f64;
        for _ in 0..evaluation.saturating_sub(2) {
            backoff *= multiplier;
            if backoff >= cap as f64 {
                return cap;
            }
        }
        if !backoff.is_finite() || backoff >= cap as f64 {
            cap
        } else {
            backoff as i64
        }
    }
}

// ── Condition ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitConditionError {
    UnknownPredicate,
    ArgsTooLarge { bytes: usize },
    DeadlineMissing,
    DeadlineInPast,
    DeadlineTooFar { limit_ms: i64 },
}

impl std::fmt::Display for WaitConditionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WaitConditionError::UnknownPredicate => write!(f, "unknown wait predicate"),
            WaitConditionError::ArgsTooLarge { bytes } => {
                write!(f, "predicate arguments are {bytes} bytes, over the bound")
            }
            WaitConditionError::DeadlineMissing => {
                write!(f, "a wait condition requires a deadline")
            }
            WaitConditionError::DeadlineInPast => write!(f, "deadline is already past"),
            WaitConditionError::DeadlineTooFar { limit_ms } => {
                write!(f, "deadline exceeds the {limit_ms}ms bound")
            }
        }
    }
}

impl std::error::Error for WaitConditionError {}

/// A durable parked-run condition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaitCondition {
    pub predicate: WaitPredicateKind,
    /// Bounded, opaque to this module.
    pub args: serde_json::Value,
    pub schedule: WaitSchedule,
    /// Absolute epoch-ms deadline. Mandatory.
    pub deadline_ms: i64,
    /// Evaluations performed so far.
    pub evaluation_count: u32,
    /// The run generation this condition was parked against.
    pub run_generation: i64,
}

impl WaitCondition {
    /// Build a validated condition.
    ///
    /// Refuses an unknown predicate, oversized arguments, a missing or past
    /// deadline, and a deadline beyond [`MAX_WAIT_DEADLINE_MS`].
    pub fn new(
        predicate: &str,
        args: serde_json::Value,
        schedule: WaitSchedule,
        deadline_ms: Option<i64>,
        now_ms: i64,
        run_generation: i64,
    ) -> Result<Self, WaitConditionError> {
        let predicate =
            WaitPredicateKind::parse(predicate).ok_or(WaitConditionError::UnknownPredicate)?;

        let encoded = serde_json::to_vec(&args).unwrap_or_default();
        if encoded.len() > MAX_PREDICATE_ARGS_BYTES {
            return Err(WaitConditionError::ArgsTooLarge {
                bytes: encoded.len(),
            });
        }

        let deadline_ms = deadline_ms.ok_or(WaitConditionError::DeadlineMissing)?;
        if deadline_ms <= now_ms {
            return Err(WaitConditionError::DeadlineInPast);
        }
        if deadline_ms.saturating_sub(now_ms) > MAX_WAIT_DEADLINE_MS {
            return Err(WaitConditionError::DeadlineTooFar {
                limit_ms: MAX_WAIT_DEADLINE_MS,
            });
        }

        Ok(Self {
            predicate,
            args,
            schedule,
            deadline_ms,
            evaluation_count: 0,
            run_generation,
        })
    }
}

// ── Decision ─────────────────────────────────────────────────────────────────

/// What the poller does with a condition after one evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum WaitDecision {
    /// Predicate holds: re-admit the run.
    Resume,
    /// Not yet: sleep until `next_evaluation_at_ms`.
    Reschedule {
        next_evaluation_at_ms: i64,
        evaluation: u32,
    },
    /// Past the deadline: settle the run as a terminal error with
    /// [`WAIT_DEADLINE_EXPIRED_CODE`]. Never a silent hang.
    ExpireDeadline { error_code: &'static str },
    /// Past the deadline on an operator hold: re-admit the run instead of
    /// failing it. Distinct from [`WaitDecision::Resume`] so the ledger
    /// records that the hold expired rather than being released.
    ResumeExpiredHold { info_code: &'static str },
    /// The run moved on without us. Drop the condition; do not resume.
    Abandon { error_code: &'static str },
}

/// Decide what happens to a parked run after one predicate evaluation.
///
/// `observed_run_generation` is the run's generation *now*. If it differs from
/// the generation the condition was parked against, the condition is abandoned
/// — a newer generation already owns the run, and resuming would double-admit
/// it. This guard runs first, before the predicate is even consulted, which is
/// what makes a crash between park and resume safe: the replayed decision sees
/// the advanced generation and declines.
///
/// A satisfied predicate outranks an expired deadline. If the thing we were
/// waiting for actually happened, resuming is more useful than failing on a
/// technicality, and the deadline exists to bound hangs, not to void completed
/// work.
pub fn decide(
    condition: &WaitCondition,
    verdict: &PredicateVerdict,
    now_ms: i64,
    observed_run_generation: i64,
) -> WaitDecision {
    if observed_run_generation != condition.run_generation {
        return WaitDecision::Abandon {
            error_code: WAIT_GENERATION_SUPERSEDED_CODE,
        };
    }

    if matches!(verdict, PredicateVerdict::Satisfied) {
        return WaitDecision::Resume;
    }

    if now_ms >= condition.deadline_ms {
        // An operator hold expires into liveness: the deadline bounds how long
        // work may silently sit, so the run resumes rather than dying. Every
        // sensor predicate keeps the fail-closed terminal expiry.
        if condition.predicate == WaitPredicateKind::OperatorRelease {
            return WaitDecision::ResumeExpiredHold {
                info_code: WAIT_OPERATOR_HOLD_EXPIRED_CODE,
            };
        }
        return WaitDecision::ExpireDeadline {
            error_code: WAIT_DEADLINE_EXPIRED_CODE,
        };
    }

    // Pending and EvaluationFailed both reschedule: a broken predicate must
    // not resume the run, and must not kill the poller either.
    let evaluation = condition.evaluation_count.saturating_add(1);
    let backoff = condition.schedule.backoff_for(evaluation.saturating_add(1));
    let next = now_ms.saturating_add(backoff).min(condition.deadline_ms);

    WaitDecision::Reschedule {
        next_evaluation_at_ms: next,
        evaluation,
    }
}

// ── Predicate arguments ──────────────────────────────────────────────────────

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

/// Longest an evaluation-failure reason may be. A predicate that returns an
/// unbounded blob must not be able to write it into the ledger.
pub const MAX_PREDICATE_REASON_BYTES: usize = 2 * 1024;

/// Upper bound on one predicate evaluation. "Bounded in time" is an authority
/// boundary of the sensor, not a tuning knob, so a larger request is refused
/// rather than clamped.
pub const MAX_PREDICATE_TIMEOUT_MS: i64 = 30_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredicateArgsError {
    pub field: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for PredicateArgsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for PredicateArgsError {}

fn invalid(field: &'static str, reason: &'static str) -> PredicateArgsError {
    PredicateArgsError { field, reason }
}

fn required_str<'a>(
    args: &'a serde_json::Value,
    field: &'static str,
) -> Result<&'a str, PredicateArgsError> {
    let value = args
        .get(field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim();
    if value.is_empty() {
        return Err(invalid(field, "missing, empty, or not a string"));
    }
    Ok(value)
}

/// Wait for a task to reach one of a set of states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskReachesStateArgs {
    pub task_id: String,
    /// Non-empty by construction: an empty set reads as either vacuously true
    /// or vacuously false, and neither is a safe default for a gate.
    pub states: Vec<String>,
}

/// Probe an external endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpProbeArgs {
    pub url: String,
    /// `None` accepts any 2xx.
    pub expect_status: Option<u16>,
    pub timeout_ms: i64,
}

/// Wait for an artifact to exist in the run's workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceArtifactArgs {
    /// Workspace-relative, validated to stay inside the workspace.
    pub path: String,
}

/// Wait for a recorded human decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanApprovalArgs {
    pub task_id: String,
    pub decision_kind: String,
    /// The exact request this wait was parked on. When set, only that
    /// request's approval releases the wait, so an earlier attempt's or run's
    /// approval of the same kind on the same task cannot.
    pub approval_request_id: Option<uuid::Uuid>,
}

/// Wait for the operator who placed a hold to release it.
///
/// The release lives inside the condition's `args` blob (`released` key),
/// written by the governed resume surface as a JSONB update on the condition
/// row. It must never be a run event: appending one would advance the run
/// generation and the decision core would abandon the condition instead of
/// resuming it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorReleaseArgs {
    /// Why the hold was placed. Bounded; evidence only.
    pub reason: Option<String>,
    /// Who released it, when a release has been recorded.
    pub released_by: Option<String>,
    /// Release time in epoch ms; `Some` iff the hold has been released.
    pub released_at_ms: Option<i64>,
}

impl HttpProbeArgs {
    /// Host of the probe URL, lowercased and without a trailing dot.
    ///
    /// Normalised the same way the egress allowlist stores its domains, so a
    /// caller cannot slip past the allowlist with `EXAMPLE.COM.` or a port
    /// suffix. Returns `None` only for shapes [`validate_probe_url`] already
    /// refuses, so the caller may treat `None` as fail-closed.
    pub fn host(&self) -> Option<String> {
        let rest = self
            .url
            .strip_prefix("http://")
            .or_else(|| self.url.strip_prefix("https://"))?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        // Drop userinfo, then the port: `user@host:443` -> `host`.
        let host = authority.rsplit('@').next().unwrap_or_default();
        let host = host.split(':').next().unwrap_or_default();
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            None
        } else {
            Some(host)
        }
    }
}

/// Validated arguments for one predicate kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PredicateArgs {
    TaskReachesState(TaskReachesStateArgs),
    HttpProbe(HttpProbeArgs),
    WorkspaceArtifact(WorkspaceArtifactArgs),
    HumanApproval(HumanApprovalArgs),
    OperatorRelease(OperatorReleaseArgs),
}

/// Reject any path that could resolve outside the workspace.
///
/// This is containment, not convenience: a sensor that can probe for
/// `../../etc/passwd` turns "does this artifact exist" into an arbitrary
/// filesystem oracle. Both separators are checked because the stored argument
/// is opaque text, not a parsed platform path.
fn validate_workspace_path(path: &str) -> Result<(), PredicateArgsError> {
    if path.contains('\0') {
        return Err(invalid("path", "must not contain a NUL byte"));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(invalid("path", "must be workspace-relative, not absolute"));
    }
    let mut chars = path.chars();
    if let (Some(_), Some(':')) = (chars.next(), chars.next()) {
        return Err(invalid("path", "must not carry a drive prefix"));
    }
    if path.split(['/', '\\']).any(|component| component == "..") {
        return Err(invalid(
            "path",
            "must not traverse outside the workspace with ..",
        ));
    }
    Ok(())
}

/// Check the probe URL's shape.
///
/// Deliberately *not* an egress control: it refuses non-`http(s)` schemes and
/// hostless URLs so a predicate cannot reach `file://` or a scheme handler, but
/// network policy — private ranges, allowlists, DNS rebinding — belongs to the
/// evaluator that actually opens the connection, which is the only layer that
/// sees the resolved address.
fn validate_probe_url(url: &str) -> Result<(), PredicateArgsError> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or_else(|| invalid("url", "must be an absolute http or https URL"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() {
        return Err(invalid("url", "must name a host"));
    }
    Ok(())
}

impl PredicateArgs {
    /// Parse and validate the opaque argument blob for `kind`.
    ///
    /// Every failure mode is a refusal: there is no partially-valid predicate,
    /// because a sensor that guesses at its own arguments is a sensor that can
    /// release a run on the wrong condition.
    #[allow(clippy::excessive_nesting, reason = "typed predicate argument parser")]
    pub fn parse(
        kind: WaitPredicateKind,
        args: &serde_json::Value,
    ) -> Result<Self, PredicateArgsError> {
        match kind {
            WaitPredicateKind::TaskReachesState => {
                let task_id = required_str(args, "task_id")?.to_string();
                let states: Vec<String> = args
                    .get("states")
                    .and_then(serde_json::Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(|state| state.trim().to_ascii_lowercase())
                            .filter(|state| !state.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if states.is_empty() {
                    return Err(invalid("states", "must list at least one task state"));
                }
                Ok(PredicateArgs::TaskReachesState(TaskReachesStateArgs {
                    task_id,
                    states,
                }))
            }
            WaitPredicateKind::HttpProbe => {
                let url = required_str(args, "url")?.to_string();
                validate_probe_url(&url)?;
                let expect_status = match args.get("expect_status") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(value) => {
                        let status = value
                            .as_u64()
                            .filter(|status| (100..=599).contains(status))
                            .ok_or_else(|| invalid("expect_status", "must be 100-599"))?;
                        Some(status as u16)
                    }
                };
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(5_000);
                if timeout_ms <= 0 || timeout_ms > MAX_PREDICATE_TIMEOUT_MS {
                    return Err(invalid("timeout_ms", "must be within the evaluation bound"));
                }
                Ok(PredicateArgs::HttpProbe(HttpProbeArgs {
                    url,
                    expect_status,
                    timeout_ms,
                }))
            }
            WaitPredicateKind::WorkspaceArtifact => {
                let path = required_str(args, "path")?.to_string();
                validate_workspace_path(&path)?;
                Ok(PredicateArgs::WorkspaceArtifact(WorkspaceArtifactArgs {
                    path,
                }))
            }
            WaitPredicateKind::HumanApproval => {
                let task_id = required_str(args, "task_id")?.to_string();
                let decision_kind = required_str(args, "decision_kind")?.to_string();
                let approval_request_id = match args.get("approval_request_id") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(value) => Some(
                        value
                            .as_str()
                            .and_then(|value| uuid::Uuid::parse_str(value.trim()).ok())
                            .ok_or_else(|| invalid("approval_request_id", "not a UUID string"))?,
                    ),
                };
                Ok(PredicateArgs::HumanApproval(HumanApprovalArgs {
                    task_id,
                    decision_kind,
                    approval_request_id,
                }))
            }
            WaitPredicateKind::OperatorRelease => {
                let reason = match args.get("reason") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(value) => {
                        let reason = value
                            .as_str()
                            .map(str::trim)
                            .filter(|reason| !reason.is_empty())
                            .ok_or_else(|| invalid("reason", "must be a non-empty string"))?;
                        if reason.len() > MAX_PREDICATE_REASON_BYTES {
                            return Err(invalid("reason", "exceeds the bounded reason length"));
                        }
                        Some(reason.to_string())
                    }
                };
                let released = match args.get("released") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(value) => {
                        let released_by = required_str(value, "by")?.to_string();
                        let released_at_ms = value
                            .get("at_ms")
                            .and_then(serde_json::Value::as_i64)
                            .filter(|at| *at > 0)
                            .ok_or_else(|| invalid("released", "at_ms must be a positive epoch"))?;
                        Some((released_by, released_at_ms))
                    }
                };
                let (released_by, released_at_ms) = match released {
                    Some((by, at)) => (Some(by), Some(at)),
                    None => (None, None),
                };
                Ok(PredicateArgs::OperatorRelease(OperatorReleaseArgs {
                    reason,
                    released_by,
                    released_at_ms,
                }))
            }
        }
    }

    /// Verdict for an observed task state.
    ///
    /// Pure on purpose: the caller performs the lookup and this decides. That
    /// split is what keeps this crate free of I/O while still owning the
    /// *meaning* of the predicate — a poller that inlined the comparison could
    /// quietly disagree with the declared arguments.
    ///
    /// A task that does not exist is `Pending`, never `Satisfied`: a missing
    /// row is an unknown, and an unknown must not release a parked run.
    pub fn task_state_verdict(
        args: &TaskReachesStateArgs,
        observed_state: Option<&str>,
    ) -> PredicateVerdict {
        match observed_state {
            None => PredicateVerdict::Pending,
            Some(state) => {
                let state = state.trim().to_ascii_lowercase();
                if args.states.iter().any(|wanted| wanted == &state) {
                    PredicateVerdict::Satisfied
                } else {
                    PredicateVerdict::Pending
                }
            }
        }
    }

    /// Verdict for an observed approval count.
    ///
    /// Fails closed on a negative count, which can only mean the caller's query
    /// went wrong: an evaluation error reschedules, where a wrong `Satisfied`
    /// would release the run on evidence that does not exist.
    pub fn human_approval_verdict(approvals: i64) -> PredicateVerdict {
        if approvals < 0 {
            return evaluation_failed("approval count query returned a negative value");
        }
        if approvals > 0 {
            PredicateVerdict::Satisfied
        } else {
            PredicateVerdict::Pending
        }
    }

    /// Verdict for an operator hold: satisfied iff a release is recorded on
    /// the condition itself. Pure — the caller reads the row, this decides.
    pub fn operator_release_verdict(args: &OperatorReleaseArgs) -> PredicateVerdict {
        if args.released_at_ms.is_some() {
            PredicateVerdict::Satisfied
        } else {
            PredicateVerdict::Pending
        }
    }

    pub fn kind(&self) -> WaitPredicateKind {
        match self {
            PredicateArgs::TaskReachesState(_) => WaitPredicateKind::TaskReachesState,
            PredicateArgs::HttpProbe(_) => WaitPredicateKind::HttpProbe,
            PredicateArgs::WorkspaceArtifact(_) => WaitPredicateKind::WorkspaceArtifact,
            PredicateArgs::HumanApproval(_) => WaitPredicateKind::HumanApproval,
            PredicateArgs::OperatorRelease(_) => WaitPredicateKind::OperatorRelease,
        }
    }
}

// ── Registry ─────────────────────────────────────────────────────────────────

/// Build an `EvaluationFailed` verdict with a bounded reason.
pub fn evaluation_failed(reason: impl Into<String>) -> PredicateVerdict {
    let mut reason = reason.into();
    if reason.len() > MAX_PREDICATE_REASON_BYTES {
        let mut end = MAX_PREDICATE_REASON_BYTES;
        while end > 0 && !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
        reason.push_str("…[truncated]");
    }
    PredicateVerdict::EvaluationFailed { reason }
}

/// Evaluates one predicate kind.
///
/// The I/O lives in the implementation — a task-state query, an HTTP probe, a
/// workspace stat, an approval lookup — so this crate keeps deciding without
/// performing effects. An implementation returns a verdict; it must not resume
/// a run, mutate task state, or write governance evidence.
pub trait PredicateEvaluator: Send + Sync {
    fn evaluate(&self, args: &PredicateArgs) -> PredicateVerdict;
}

/// The predicate registry a poller consults.
///
/// Every path out of [`PredicateRegistry::evaluate`] is a verdict, never a
/// propagated error or an unwind: an evaluation that fails reschedules under
/// backoff, and a run is released only on an explicit `Satisfied`.
#[derive(Default, Clone)]
pub struct PredicateRegistry {
    evaluators: BTreeMap<&'static str, Arc<dyn PredicateEvaluator>>,
}

impl PredicateRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, kind: WaitPredicateKind, evaluator: Arc<dyn PredicateEvaluator>) {
        self.evaluators.insert(kind.as_str(), evaluator);
    }

    pub fn is_registered(&self, kind: WaitPredicateKind) -> bool {
        self.evaluators.contains_key(kind.as_str())
    }

    /// Kinds with no evaluator, so a deployment can assert its own coverage
    /// instead of discovering a gap when a run is already parked.
    pub fn missing_kinds(&self) -> Vec<WaitPredicateKind> {
        [
            WaitPredicateKind::TaskReachesState,
            WaitPredicateKind::HttpProbe,
            WaitPredicateKind::WorkspaceArtifact,
            WaitPredicateKind::HumanApproval,
            WaitPredicateKind::OperatorRelease,
        ]
        .into_iter()
        .filter(|kind| !self.is_registered(*kind))
        .collect()
    }

    /// Evaluate a parked condition, failing closed at every step.
    ///
    /// Arguments are validated *before* an evaluator is consulted, so a
    /// malformed condition never reaches code that performs I/O. A panicking
    /// evaluator is contained and reported as an evaluation failure rather than
    /// unwinding into the poller.
    pub fn evaluate(&self, condition: &WaitCondition) -> PredicateVerdict {
        let args = match PredicateArgs::parse(condition.predicate, &condition.args) {
            Ok(args) => args,
            Err(error) => {
                return evaluation_failed(format!("invalid predicate arguments: {error}"))
            }
        };
        let Some(evaluator) = self.evaluators.get(condition.predicate.as_str()) else {
            return evaluation_failed(format!(
                "no evaluator registered for predicate {}",
                condition.predicate.as_str()
            ));
        };
        match catch_unwind(AssertUnwindSafe(|| evaluator.evaluate(&args))) {
            Ok(PredicateVerdict::EvaluationFailed { reason }) => evaluation_failed(reason),
            Ok(verdict) => verdict,
            Err(_) => evaluation_failed("predicate panicked during evaluation"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_700_000_000_000;
    const GEN: i64 = 7;

    fn condition() -> WaitCondition {
        WaitCondition::new(
            "task_reaches_state",
            json!({ "task_id": "abc", "states": ["done"] }),
            WaitSchedule {
                initial_backoff_ms: 1_000,
                max_backoff_ms: 10_000,
                backoff_multiplier: 2.0,
            },
            Some(NOW + 60_000),
            NOW,
            GEN,
        )
        .expect("valid condition")
    }

    // ── construction ─────────────────────────────────────────────────────────

    #[test]
    fn a_parked_run_does_not_use_the_terminal_waiting_status() {
        assert_eq!(DEFERRED_RUN_STATUS, "deferred");
        assert_ne!(DEFERRED_RUN_STATUS, "waiting");
    }

    #[test]
    fn unknown_predicates_fail_closed() {
        let err = WaitCondition::new(
            "wait_for_vibes",
            json!({}),
            WaitSchedule::default(),
            Some(NOW + 1_000),
            NOW,
            GEN,
        )
        .unwrap_err();
        assert_eq!(err, WaitConditionError::UnknownPredicate);
    }

    #[test]
    fn every_predicate_kind_round_trips() {
        for kind in [
            WaitPredicateKind::TaskReachesState,
            WaitPredicateKind::HttpProbe,
            WaitPredicateKind::WorkspaceArtifact,
            WaitPredicateKind::HumanApproval,
            WaitPredicateKind::OperatorRelease,
        ] {
            assert_eq!(WaitPredicateKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(
            WaitPredicateKind::parse("  HTTP_PROBE "),
            Some(WaitPredicateKind::HttpProbe)
        );
    }

    #[test]
    fn a_deadline_is_mandatory() {
        let err = WaitCondition::new(
            "http_probe",
            json!({}),
            WaitSchedule::default(),
            None,
            NOW,
            GEN,
        )
        .unwrap_err();
        assert_eq!(err, WaitConditionError::DeadlineMissing);
    }

    #[test]
    fn a_past_deadline_is_refused_at_construction() {
        let err = WaitCondition::new(
            "http_probe",
            json!({}),
            WaitSchedule::default(),
            Some(NOW - 1),
            NOW,
            GEN,
        )
        .unwrap_err();
        assert_eq!(err, WaitConditionError::DeadlineInPast);
    }

    #[test]
    fn a_deadline_beyond_the_bound_is_refused_not_clamped() {
        let err = WaitCondition::new(
            "http_probe",
            json!({}),
            WaitSchedule::default(),
            Some(NOW + MAX_WAIT_DEADLINE_MS + 1),
            NOW,
            GEN,
        )
        .unwrap_err();
        assert_eq!(
            err,
            WaitConditionError::DeadlineTooFar {
                limit_ms: MAX_WAIT_DEADLINE_MS
            }
        );
    }

    #[test]
    fn oversized_predicate_arguments_are_refused() {
        let big = json!({ "blob": "x".repeat(MAX_PREDICATE_ARGS_BYTES + 1) });
        let err = WaitCondition::new(
            "http_probe",
            big,
            WaitSchedule::default(),
            Some(NOW + 1_000),
            NOW,
            GEN,
        )
        .unwrap_err();
        assert!(matches!(err, WaitConditionError::ArgsTooLarge { .. }));
    }

    // ── generation guard ─────────────────────────────────────────────────────

    #[test]
    fn a_superseded_run_is_abandoned_before_the_predicate_is_consulted() {
        // Even a satisfied predicate must not resume a run whose generation
        // advanced — a newer generation already owns it.
        let decision = decide(&condition(), &PredicateVerdict::Satisfied, NOW + 1, GEN + 1);
        assert_eq!(
            decision,
            WaitDecision::Abandon {
                error_code: WAIT_GENERATION_SUPERSEDED_CODE
            }
        );
    }

    #[test]
    fn the_generation_guard_outranks_an_expired_deadline() {
        let c = condition();
        let decision = decide(&c, &PredicateVerdict::Pending, c.deadline_ms + 1, GEN + 99);
        assert!(matches!(decision, WaitDecision::Abandon { .. }));
    }

    #[test]
    fn a_replayed_decision_after_a_crash_declines_rather_than_double_resuming() {
        let c = condition();
        // First pass resumes.
        assert_eq!(
            decide(&c, &PredicateVerdict::Satisfied, NOW + 1, GEN),
            WaitDecision::Resume
        );
        // The resume advanced the run's generation; replaying the same
        // decision must not resume it a second time.
        assert!(matches!(
            decide(&c, &PredicateVerdict::Satisfied, NOW + 1, GEN + 1),
            WaitDecision::Abandon { .. }
        ));
    }

    // ── resume / reschedule / expiry ─────────────────────────────────────────

    #[test]
    fn a_satisfied_predicate_resumes_the_run() {
        assert_eq!(
            decide(&condition(), &PredicateVerdict::Satisfied, NOW + 1, GEN),
            WaitDecision::Resume
        );
    }

    #[test]
    fn a_satisfied_predicate_outranks_an_expired_deadline() {
        let c = condition();
        assert_eq!(
            decide(&c, &PredicateVerdict::Satisfied, c.deadline_ms + 5_000, GEN),
            WaitDecision::Resume
        );
    }

    #[test]
    fn a_pending_predicate_reschedules_under_backoff() {
        let c = condition();
        match decide(&c, &PredicateVerdict::Pending, NOW, GEN) {
            WaitDecision::Reschedule {
                next_evaluation_at_ms,
                evaluation,
            } => {
                assert_eq!(evaluation, 1);
                assert_eq!(next_evaluation_at_ms, NOW + 1_000);
            }
            other => panic!("expected reschedule, got {other:?}"),
        }
    }

    #[test]
    fn backoff_grows_with_the_evaluation_count_and_caps() {
        let schedule = WaitSchedule {
            initial_backoff_ms: 1_000,
            max_backoff_ms: 10_000,
            backoff_multiplier: 2.0,
        };
        assert_eq!(schedule.backoff_for(1), 0);
        assert_eq!(schedule.backoff_for(2), 1_000);
        assert_eq!(schedule.backoff_for(3), 2_000);
        assert_eq!(schedule.backoff_for(4), 4_000);
        assert_eq!(schedule.backoff_for(5), 8_000);
        assert_eq!(schedule.backoff_for(6), 10_000, "capped");
        assert_eq!(schedule.backoff_for(500), 10_000);
    }

    #[test]
    fn a_shrinking_or_hostile_multiplier_cannot_shorten_the_wait() {
        let schedule = WaitSchedule {
            initial_backoff_ms: 1_000,
            max_backoff_ms: 10_000,
            backoff_multiplier: 0.01,
        };
        assert_eq!(schedule.backoff_for(2), 1_000);
        assert_eq!(schedule.backoff_for(9), 1_000);
    }

    #[test]
    fn a_negative_schedule_degrades_to_zero_rather_than_a_negative_wait() {
        let schedule = WaitSchedule {
            initial_backoff_ms: -5_000,
            max_backoff_ms: -1,
            backoff_multiplier: 2.0,
        };
        assert!(schedule.backoff_for(3) >= 0);
    }

    #[test]
    fn a_reschedule_never_overshoots_the_deadline() {
        let c = WaitCondition::new(
            "http_probe",
            json!({}),
            WaitSchedule {
                initial_backoff_ms: 600_000,
                max_backoff_ms: 600_000,
                backoff_multiplier: 1.0,
            },
            Some(NOW + 5_000),
            NOW,
            GEN,
        )
        .expect("valid");
        match decide(&c, &PredicateVerdict::Pending, NOW, GEN) {
            WaitDecision::Reschedule {
                next_evaluation_at_ms,
                ..
            } => assert_eq!(
                next_evaluation_at_ms, c.deadline_ms,
                "the next wake must not be scheduled past the deadline"
            ),
            other => panic!("expected reschedule, got {other:?}"),
        }
    }

    #[test]
    fn passing_the_deadline_expires_with_a_distinct_code() {
        let c = condition();
        let decision = decide(&c, &PredicateVerdict::Pending, c.deadline_ms, GEN);
        assert_eq!(
            decision,
            WaitDecision::ExpireDeadline {
                error_code: WAIT_DEADLINE_EXPIRED_CODE
            }
        );
        // A timed-out sensor must be distinguishable from a failed step.
        assert_ne!(WAIT_DEADLINE_EXPIRED_CODE, WAIT_GENERATION_SUPERSEDED_CODE);
    }

    // ── broken predicates ────────────────────────────────────────────────────

    #[test]
    fn a_failed_evaluation_reschedules_and_never_resumes() {
        let c = condition();
        let verdict = PredicateVerdict::EvaluationFailed {
            reason: "probe timed out".into(),
        };
        match decide(&c, &verdict, NOW, GEN) {
            WaitDecision::Reschedule { evaluation, .. } => assert_eq!(evaluation, 1),
            other => panic!("a broken predicate must not resume the run: {other:?}"),
        }
    }

    #[test]
    fn a_failed_evaluation_still_respects_the_deadline() {
        let c = condition();
        let verdict = PredicateVerdict::EvaluationFailed {
            reason: "probe panicked".into(),
        };
        assert_eq!(
            decide(&c, &verdict, c.deadline_ms + 1, GEN),
            WaitDecision::ExpireDeadline {
                error_code: WAIT_DEADLINE_EXPIRED_CODE
            }
        );
    }

    #[test]
    fn repeated_failures_back_off_instead_of_hot_looping() {
        let mut c = condition();
        c.evaluation_count = 3;
        match decide(
            &c,
            &PredicateVerdict::EvaluationFailed {
                reason: "still broken".into(),
            },
            NOW,
            GEN,
        ) {
            WaitDecision::Reschedule {
                next_evaluation_at_ms,
                evaluation,
            } => {
                assert_eq!(evaluation, 4);
                assert!(
                    next_evaluation_at_ms > NOW + 1_000,
                    "backoff must grow with repeated failures"
                );
            }
            other => panic!("expected reschedule, got {other:?}"),
        }
    }

    // ── serialization ────────────────────────────────────────────────────────

    #[test]
    fn a_condition_round_trips_through_json() {
        let c = condition();
        let encoded = serde_json::to_string(&c).expect("serialize");
        let decoded: WaitCondition = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, c);
    }

    #[test]
    fn decisions_serialize_with_readable_tags() {
        let encoded = serde_json::to_string(&WaitDecision::ExpireDeadline {
            error_code: WAIT_DEADLINE_EXPIRED_CODE,
        })
        .expect("serialize");
        assert!(encoded.contains("expire_deadline"), "{encoded}");
        assert!(encoded.contains(WAIT_DEADLINE_EXPIRED_CODE), "{encoded}");
    }

    // ── Predicate arguments ──────────────────────────────────────────────────

    fn parse(kind: WaitPredicateKind, args: serde_json::Value) -> Result<PredicateArgs, String> {
        PredicateArgs::parse(kind, &args).map_err(|error| error.to_string())
    }

    #[test]
    fn task_state_args_require_a_task_and_a_non_empty_state_set() {
        let ok = parse(
            WaitPredicateKind::TaskReachesState,
            json!({"task_id": "t-1", "states": ["Done", " closed "]}),
        )
        .expect("parses");
        assert_eq!(
            ok,
            PredicateArgs::TaskReachesState(TaskReachesStateArgs {
                task_id: "t-1".into(),
                // Normalised, so a caller cannot miss a match on casing alone.
                states: vec!["done".into(), "closed".into()],
            })
        );

        // An empty state set is the dangerous one: it reads as vacuously true
        // or vacuously false depending on the evaluator, so it is refused.
        for bad in [
            json!({"task_id": "t-1", "states": []}),
            json!({"task_id": "t-1", "states": ["", "   "]}),
            json!({"task_id": "t-1"}),
            json!({"task_id": "", "states": ["done"]}),
            json!({"states": ["done"]}),
        ] {
            assert!(
                parse(WaitPredicateKind::TaskReachesState, bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_workspace_artifact_predicate_cannot_escape_the_workspace() {
        assert!(parse(
            WaitPredicateKind::WorkspaceArtifact,
            json!({"path": "build/report.json"})
        )
        .is_ok());

        // Otherwise "does this artifact exist" becomes an arbitrary filesystem
        // oracle. Both separators, because the stored argument is opaque text.
        for traversal in [
            "/etc/passwd",
            "../../etc/passwd",
            "build/../../etc/passwd",
            "..\\..\\windows\\system32",
            "\\\\server\\share",
            "C:/Windows",
            "build/\0/report.json",
        ] {
            assert!(
                parse(
                    WaitPredicateKind::WorkspaceArtifact,
                    json!({ "path": traversal })
                )
                .is_err(),
                "{traversal}"
            );
        }
    }

    #[test]
    fn an_http_probe_refuses_non_http_schemes_and_unbounded_timeouts() {
        let ok = parse(
            WaitPredicateKind::HttpProbe,
            json!({"url": "https://ci.example.com/status", "expect_status": 200}),
        )
        .expect("parses");
        assert_eq!(
            ok,
            PredicateArgs::HttpProbe(HttpProbeArgs {
                url: "https://ci.example.com/status".into(),
                expect_status: Some(200),
                timeout_ms: 5_000,
            })
        );

        for bad_url in [
            "file:///etc/passwd",
            "ftp://example.com",
            "javascript:alert(1)",
            "example.com/status",
            "http://",
            "https:///no-host",
        ] {
            assert!(
                parse(WaitPredicateKind::HttpProbe, json!({ "url": bad_url })).is_err(),
                "{bad_url}"
            );
        }

        // Evaluation is bounded in time by the sensor's authority boundary, so
        // an over-long or nonsensical timeout is refused, never clamped.
        for bad_timeout in [0, -1, MAX_PREDICATE_TIMEOUT_MS + 1, i64::MAX] {
            assert!(
                parse(
                    WaitPredicateKind::HttpProbe,
                    json!({"url": "https://x.test/y", "timeout_ms": bad_timeout})
                )
                .is_err(),
                "{bad_timeout}"
            );
        }
        assert!(parse(
            WaitPredicateKind::HttpProbe,
            json!({"url": "https://x.test/y", "expect_status": 999})
        )
        .is_err());
    }

    #[test]
    fn a_probe_host_is_normalised_the_way_the_egress_allowlist_stores_it() {
        let host =
            |url: &str| match parse(WaitPredicateKind::HttpProbe, json!({ "url": url })).unwrap() {
                PredicateArgs::HttpProbe(args) => args.host(),
                other => panic!("{other:?}"),
            };
        assert_eq!(
            host("https://ci.example.com/status"),
            Some("ci.example.com".into())
        );
        // Case, trailing dot, port and userinfo must not create a host the
        // allowlist fails to match while the request still reaches it.
        assert_eq!(
            host("https://CI.Example.COM./status"),
            Some("ci.example.com".into())
        );
        assert_eq!(
            host("https://ci.example.com:8443/status"),
            Some("ci.example.com".into())
        );
        assert_eq!(
            host("https://user@ci.example.com/status"),
            Some("ci.example.com".into())
        );
        assert_eq!(host("http://ci.example.com"), Some("ci.example.com".into()));
    }

    #[test]
    fn human_approval_requires_both_the_task_and_the_decision_kind() {
        assert!(parse(
            WaitPredicateKind::HumanApproval,
            json!({"task_id": "t-1", "decision_kind": "release"})
        )
        .is_ok());
        assert!(parse(WaitPredicateKind::HumanApproval, json!({"task_id": "t-1"})).is_err());
        assert!(
            parse(
                WaitPredicateKind::HumanApproval,
                json!({"task_id": "t-1", "decision_kind": "release", "approval_request_id": "nope"})
            )
            .is_err(),
            "a pinned approval must name a real request id"
        );
        let request_id = "6f9b1e2c-1d1e-4b9a-9c8e-2f7a3d4b5c6d";
        assert!(matches!(
            parse(
                WaitPredicateKind::HumanApproval,
                json!({"task_id": "t-1", "decision_kind": "release", "approval_request_id": request_id})
            ),
            Ok(PredicateArgs::HumanApproval(HumanApprovalArgs { approval_request_id: Some(id), .. }))
                if id.to_string() == request_id
        ));
        assert!(parse(
            WaitPredicateKind::HumanApproval,
            json!({"decision_kind": "release"})
        )
        .is_err());
    }

    // ── Registry ─────────────────────────────────────────────────────────────

    struct Fixed(PredicateVerdict);
    impl PredicateEvaluator for Fixed {
        fn evaluate(&self, _args: &PredicateArgs) -> PredicateVerdict {
            self.0.clone()
        }
    }

    struct Panicking;
    impl PredicateEvaluator for Panicking {
        fn evaluate(&self, _args: &PredicateArgs) -> PredicateVerdict {
            panic!("evaluator exploded");
        }
    }

    fn condition_for(kind: &str, args: serde_json::Value) -> WaitCondition {
        WaitCondition::new(
            kind,
            args,
            WaitSchedule::default(),
            Some(NOW + 60_000),
            NOW,
            GEN,
        )
        .expect("condition")
    }

    fn registry_with(
        kind: WaitPredicateKind,
        evaluator: Arc<dyn PredicateEvaluator>,
    ) -> PredicateRegistry {
        let mut registry = PredicateRegistry::new();
        registry.register(kind, evaluator);
        registry
    }

    #[test]
    fn an_unregistered_predicate_fails_closed_rather_than_resuming() {
        let registry = PredicateRegistry::new();
        assert_eq!(
            registry.missing_kinds().len(),
            5,
            "an empty registry covers nothing"
        );
        let verdict = registry.evaluate(&condition_for(
            "human_approval",
            json!({"task_id": "t-1", "decision_kind": "release"}),
        ));
        assert!(matches!(verdict, PredicateVerdict::EvaluationFailed { .. }));
        assert_ne!(verdict, PredicateVerdict::Satisfied);
    }

    #[test]
    fn malformed_arguments_are_refused_before_any_evaluator_runs() {
        // The evaluator panics if reached. A malformed condition must be
        // rejected by argument validation first, so nothing that performs I/O
        // is ever handed an unvalidated argument blob.
        let registry = registry_with(WaitPredicateKind::WorkspaceArtifact, Arc::new(Panicking));
        let verdict = registry.evaluate(&condition_for(
            "workspace_artifact",
            json!({"path": "../../etc/passwd"}),
        ));
        match verdict {
            PredicateVerdict::EvaluationFailed { reason } => {
                assert!(reason.contains("invalid predicate arguments"), "{reason}");
                assert!(!reason.contains("panicked"), "{reason}");
            }
            other => panic!("expected an evaluation failure, got {other:?}"),
        }
    }

    #[test]
    fn a_panicking_predicate_is_contained_and_never_kills_the_poller() {
        let registry = registry_with(WaitPredicateKind::WorkspaceArtifact, Arc::new(Panicking));
        let verdict = registry.evaluate(&condition_for(
            "workspace_artifact",
            json!({"path": "build/out.json"}),
        ));
        match verdict {
            PredicateVerdict::EvaluationFailed { reason } => {
                assert!(reason.contains("panicked"), "{reason}")
            }
            other => panic!("expected an evaluation failure, got {other:?}"),
        }
    }

    #[test]
    fn an_oversized_failure_reason_is_bounded() {
        let registry = registry_with(
            WaitPredicateKind::WorkspaceArtifact,
            Arc::new(Fixed(PredicateVerdict::EvaluationFailed {
                reason: "x".repeat(MAX_PREDICATE_REASON_BYTES * 4),
            })),
        );
        let verdict = registry.evaluate(&condition_for(
            "workspace_artifact",
            json!({"path": "build/out.json"}),
        ));
        match verdict {
            PredicateVerdict::EvaluationFailed { reason } => assert!(
                reason.len() < MAX_PREDICATE_REASON_BYTES * 2,
                "reason was {} bytes",
                reason.len()
            ),
            other => panic!("expected an evaluation failure, got {other:?}"),
        }
    }

    #[test]
    fn a_multibyte_reason_is_truncated_on_a_character_boundary() {
        // Truncating mid-character would panic inside the bounding code itself.
        let registry = registry_with(
            WaitPredicateKind::WorkspaceArtifact,
            Arc::new(Fixed(PredicateVerdict::EvaluationFailed {
                reason: "é".repeat(MAX_PREDICATE_REASON_BYTES),
            })),
        );
        let verdict = registry.evaluate(&condition_for(
            "workspace_artifact",
            json!({"path": "build/out.json"}),
        ));
        assert!(matches!(verdict, PredicateVerdict::EvaluationFailed { .. }));
    }

    #[test]
    fn only_an_explicit_satisfied_verdict_releases_a_parked_run() {
        let satisfied = registry_with(
            WaitPredicateKind::WorkspaceArtifact,
            Arc::new(Fixed(PredicateVerdict::Satisfied)),
        );
        let condition = condition_for("workspace_artifact", json!({"path": "build/out.json"}));
        assert_eq!(satisfied.evaluate(&condition), PredicateVerdict::Satisfied);
        assert_eq!(
            decide(&condition, &satisfied.evaluate(&condition), NOW, GEN),
            WaitDecision::Resume
        );

        // Every other registry outcome reschedules instead of resuming.
        for registry in [
            PredicateRegistry::new(),
            registry_with(WaitPredicateKind::WorkspaceArtifact, Arc::new(Panicking)),
            registry_with(
                WaitPredicateKind::WorkspaceArtifact,
                Arc::new(Fixed(PredicateVerdict::Pending)),
            ),
        ] {
            let verdict = registry.evaluate(&condition);
            assert_ne!(verdict, PredicateVerdict::Satisfied);
            assert!(matches!(
                decide(&condition, &verdict, NOW, GEN),
                WaitDecision::Reschedule { .. }
            ));
        }
    }

    #[test]
    fn a_task_state_predicate_never_releases_on_an_unknown() {
        let args = TaskReachesStateArgs {
            task_id: "t-1".into(),
            states: vec!["done".into(), "closed".into()],
        };
        assert_eq!(
            PredicateArgs::task_state_verdict(&args, Some("done")),
            PredicateVerdict::Satisfied
        );
        // Casing and padding are normalised on both sides.
        assert_eq!(
            PredicateArgs::task_state_verdict(&args, Some(" CLOSED ")),
            PredicateVerdict::Satisfied
        );
        assert_eq!(
            PredicateArgs::task_state_verdict(&args, Some("in_progress")),
            PredicateVerdict::Pending
        );
        // A missing task is an unknown, and an unknown must never release a
        // parked run.
        assert_eq!(
            PredicateArgs::task_state_verdict(&args, None),
            PredicateVerdict::Pending
        );
    }

    #[test]
    fn an_approval_predicate_fails_closed_on_an_impossible_count() {
        assert_eq!(
            PredicateArgs::human_approval_verdict(1),
            PredicateVerdict::Satisfied
        );
        assert_eq!(
            PredicateArgs::human_approval_verdict(0),
            PredicateVerdict::Pending
        );
        // A negative count means the query went wrong. Reschedule as an
        // evaluation failure rather than guessing either way.
        assert!(matches!(
            PredicateArgs::human_approval_verdict(-1),
            PredicateVerdict::EvaluationFailed { .. }
        ));
    }

    #[test]
    fn a_registered_registry_reports_no_missing_kinds() {
        let mut registry = PredicateRegistry::new();
        for kind in [
            WaitPredicateKind::TaskReachesState,
            WaitPredicateKind::HttpProbe,
            WaitPredicateKind::WorkspaceArtifact,
            WaitPredicateKind::HumanApproval,
            WaitPredicateKind::OperatorRelease,
        ] {
            registry.register(kind, Arc::new(Fixed(PredicateVerdict::Pending)));
        }
        assert!(registry.missing_kinds().is_empty());
    }

    #[test]
    fn operator_release_parses_and_round_trips() {
        assert_eq!(
            WaitPredicateKind::parse("operator_release"),
            Some(WaitPredicateKind::OperatorRelease)
        );
        assert_eq!(
            WaitPredicateKind::OperatorRelease.as_str(),
            "operator_release"
        );
    }

    #[test]
    fn operator_release_args_accept_a_hold_and_a_release() {
        let held = PredicateArgs::parse(
            WaitPredicateKind::OperatorRelease,
            &serde_json::json!({"reason": "hold for review"}),
        )
        .expect("a bare hold parses");
        let PredicateArgs::OperatorRelease(held) = held else {
            panic!("wrong args variant");
        };
        assert_eq!(held.reason.as_deref(), Some("hold for review"));
        assert_eq!(held.released_at_ms, None);
        assert_eq!(
            PredicateArgs::operator_release_verdict(&held),
            PredicateVerdict::Pending
        );

        let released = PredicateArgs::parse(
            WaitPredicateKind::OperatorRelease,
            &serde_json::json!({"reason": "hold", "released": {"by": "operator@acme", "at_ms": 1000}}),
        )
        .expect("a released hold parses");
        let PredicateArgs::OperatorRelease(released) = released else {
            panic!("wrong args variant");
        };
        assert_eq!(released.released_by.as_deref(), Some("operator@acme"));
        assert_eq!(
            PredicateArgs::operator_release_verdict(&released),
            PredicateVerdict::Satisfied
        );

        // A malformed release must refuse, never read as an unreleased hold:
        // parsing away the release record would resume-block forever silently.
        assert!(PredicateArgs::parse(
            WaitPredicateKind::OperatorRelease,
            &serde_json::json!({"released": {"by": "operator@acme"}}),
        )
        .is_err());
    }

    #[test]
    fn expired_operator_hold_resumes_instead_of_failing() {
        let condition = WaitCondition::new(
            "operator_release",
            serde_json::json!({"reason": "hold"}),
            WaitSchedule::default(),
            Some(NOW + 1_000),
            NOW,
            7,
        )
        .expect("condition builds");
        let decision = decide(&condition, &PredicateVerdict::Pending, NOW + 2_000, 7);
        assert_eq!(
            decision,
            WaitDecision::ResumeExpiredHold {
                info_code: WAIT_OPERATOR_HOLD_EXPIRED_CODE
            }
        );
        // The generation guard still outranks the hold policy: a superseded
        // hold must abandon, never resume into a run a newer owner holds.
        let superseded = decide(&condition, &PredicateVerdict::Pending, NOW + 2_000, 8);
        assert_eq!(
            superseded,
            WaitDecision::Abandon {
                error_code: WAIT_GENERATION_SUPERSEDED_CODE
            }
        );
        // Sensor predicates keep the terminal expiry.
        let sensor = WaitCondition::new(
            "task_reaches_state",
            serde_json::json!({"task_id": "t", "states": ["done"]}),
            WaitSchedule::default(),
            Some(NOW + 1_000),
            NOW,
            7,
        )
        .expect("condition builds");
        assert_eq!(
            decide(&sensor, &PredicateVerdict::Pending, NOW + 2_000, 7),
            WaitDecision::ExpireDeadline {
                error_code: WAIT_DEADLINE_EXPIRED_CODE
            }
        );
    }
}

/// Focused PostgreSQL evidence for the `deferred` run status and the
/// `run_wait_conditions` park record (migration
/// `20260731110000__run_wait_conditions.sql`).
///
/// The load-bearing case is [`a_deferred_run_cannot_reach_terminal_settlement`]:
/// the whole reason a parked run may not reuse `waiting` is that `waiting` is
/// routed through terminal settlement, so the new status is only safe if it is
/// provably outside that path.
#[cfg(test)]
mod pg_tests {
    use uuid::Uuid;

    async fn seed_company_and_task(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'sensor','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id)
    }

    async fn insert_run(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        status: &str,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .fetch_one(pool)
        .await
    }

    async fn park(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        run_id: Uuid,
        predicate: &str,
        args: &str,
        offset_secs: i64,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar(
            r#"INSERT INTO run_wait_conditions
                 (company_id, run_id, run_generation, predicate, args,
                  next_evaluation_at, deadline_at)
               VALUES($1,$2,0,$3,$4::jsonb,
                      now() + ($5 || ' seconds')::interval,
                      now() + interval '1 hour')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(predicate)
        .bind(args)
        .bind(offset_secs.to_string())
        .fetch_one(pool)
        .await
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn deferred_is_a_live_run_status_that_never_finishes(pool: sqlx::PgPool) {
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-deferred-live").await;
        let run_id = insert_run(&pool, company_id, task_id, "deferred")
            .await
            .expect("deferred must be admitted by agent_runs_status_chk");

        // Live work: parking must not stamp finished_at, which is precisely
        // what reusing `waiting` would have done.
        let finished: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT finished_at FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(finished.is_none(), "a parked run is not finished");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_deferred_run_cannot_reach_terminal_settlement(pool: sqlx::PgPool) {
        // The adversarial case. `tasks_promote_terminal_run` promotes a run to
        // 'success' only from 'settlement_pending'. A deferred run must sit
        // outside that path entirely, so it can never be promoted and can never
        // become a task's terminal run.
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-deferred-terminal").await;
        let run_id = insert_run(&pool, company_id, task_id, "deferred")
            .await
            .unwrap();

        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .ok();

        let (status, finished): (String, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as("SELECT status, finished_at FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "deferred", "nothing may promote a deferred run");
        assert!(finished.is_none());

        let terminal_run: Option<Uuid> =
            sqlx::query_scalar("SELECT terminal_run_id FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            terminal_run.is_none(),
            "a deferred run must never become a task's terminal run"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn parking_a_run_releases_the_canonical_running_slot(pool: sqlx::PgPool) {
        // `agent_runs_single_canonical_running_task` rejects a second
        // *running* run for the same task. Deferring the first must therefore
        // let another start — this is slot release, observed at the database.
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-slot-release").await;
        let first = insert_run(&pool, company_id, task_id, "running")
            .await
            .unwrap();

        assert!(
            insert_run(&pool, company_id, task_id, "running")
                .await
                .is_err(),
            "two running runs for one task must be refused"
        );

        sqlx::query("UPDATE agent_runs SET status='deferred' WHERE id=$1")
            .bind(first)
            .execute(&pool)
            .await
            .unwrap();

        insert_run(&pool, company_id, task_id, "running")
            .await
            .expect("a parked run must free the canonical running slot");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_park_record_fails_closed_on_hostile_input(pool: sqlx::PgPool) {
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-fail-closed").await;
        let run_id = insert_run(&pool, company_id, task_id, "deferred")
            .await
            .unwrap();

        // Unknown predicate: fails closed at the database, not only in the
        // registry, so a direct writer cannot park on an unevaluable condition.
        assert!(
            park(&pool, company_id, run_id, "rm_minus_rf", "{}", 60)
                .await
                .is_err(),
            "unknown predicate must be refused"
        );

        // Oversized arguments: bounded input is a precondition for bounded
        // evaluation.
        let huge = format!(r#"{{"blob":"{}"}}"#, "x".repeat(5000));
        assert!(
            park(&pool, company_id, run_id, "http_probe", &huge, 60)
                .await
                .is_err(),
            "oversized args must be refused"
        );

        // A reschedule past the deadline would hang instead of expiring.
        assert!(
            park(&pool, company_id, run_id, "http_probe", "{}", 7_200)
                .await
                .is_err(),
            "next evaluation must not overshoot the deadline"
        );

        // The valid shape still parks.
        park(&pool, company_id, run_id, "http_probe", "{}", 60)
            .await
            .expect("a well-formed condition parks");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_deferred_snapshot_cannot_be_staged_into_settlement(pool: sqlx::PgPool) {
        // Pins the predicate `stage_settlement_pending_snapshot_tx` uses: it
        // moves a snapshot to 'settlement_pending' only FROM 'running'. A
        // parked run is therefore unstageable, which is the snapshot-side twin
        // of `a_deferred_run_cannot_reach_terminal_settlement`. If that WHERE
        // clause ever widened to include 'deferred', a parked run could be
        // settled while it was still waiting on its predicate.
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-no-settle").await;
        let run_id = insert_run(&pool, company_id, task_id, "deferred")
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO task_run_snapshots(company_id,task_id,run_id,run_status) \
             VALUES($1,$2,$3,'deferred')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("task_run_snapshots must admit deferred");

        let staged = sqlx::query(
            "UPDATE task_run_snapshots SET run_status='settlement_pending' \
             WHERE company_id=$1 AND task_id=$2 AND run_status='running'",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(staged, 0, "a deferred snapshot must not be stageable");

        let status: String = sqlx::query_scalar(
            "SELECT run_status FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "deferred");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_run_parks_once_and_its_condition_cascades(pool: sqlx::PgPool) {
        let (company_id, task_id) = seed_company_and_task(&pool, "wait-once-cascade").await;
        let run_id = insert_run(&pool, company_id, task_id, "deferred")
            .await
            .unwrap();

        park(&pool, company_id, run_id, "human_approval", "{}", 60)
            .await
            .unwrap();
        // Double-park would re-admit the run twice on resume.
        assert!(
            park(&pool, company_id, run_id, "http_probe", "{}", 60)
                .await
                .is_err(),
            "a run may hold only one live wait condition"
        );

        sqlx::query("DELETE FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let orphans: i64 =
            sqlx::query_scalar("SELECT count(*) FROM run_wait_conditions WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(orphans, 0, "a condition must cascade with its run");
    }
}
