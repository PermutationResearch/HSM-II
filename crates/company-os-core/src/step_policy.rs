//! Declarative step policy: predecessor trigger rules and retry policy.
//!
//! Bead: `hsm-airflow-primitives-nwy.5`.
//!
//! # Why this is a unification, not a new mechanism
//!
//! Two retry notions already exist and neither is replaced here:
//!
//! - `ReplanAction::Retry` (`src/company_os/replanner.rs`) — a *governed graph
//!   surgery* decision that requires an authored replan receipt. It answers
//!   "should a human or policy re-shape the plan after a failure?".
//! - The outbox lease retry (`attempt_count` / `next_attempt_at`, same file) —
//!   *mechanical delivery* redrive for a queued effect.
//!
//! Neither says "this step declares how many attempts it gets, under which
//! failure classes, with what backoff". That is what [`RetryPolicy`] is for. It
//! is data attached to a step, evaluated by [`RetryPolicy::decide`], so the
//! answer is uniform instead of hand-rolled per call site.
//!
//! # Two corrections this module encodes
//!
//! **The current dependency gate is `all_done`, not `all_success`.**
//! `FRONTIER_DEPENDENCY_GATE_SQL` admits a task when every predecessor is in
//! `('done', 'closed', 'cancelled')` — so a *cancelled* predecessor already
//! unblocks its successor today. [`TriggerRule::AllDone`] is therefore the
//! default and the compatibility rule; [`TriggerRule::AllSuccess`] is strictly
//! stronger and changes behaviour, so it must be opted into per step.
//!
//! **Tasks have no `failed` state.** The vocabulary is
//! `done | closed | cancelled | open | in_progress | blocked | waiting_admin`
//! (plus the internal `close_pending`). Failure lives on the *run*, as
//! `agent_runs.status = 'error'`. A trigger rule therefore cannot be evaluated
//! from task state alone: [`derive_outcome`] combines the task state with the
//! task's terminal run status to produce a [`PredecessorOutcome`], and the
//! rules are evaluated over that.

use serde::{Deserialize, Serialize};

// ── Predecessor outcome ──────────────────────────────────────────────────────

/// What a predecessor settled to, from the successor's point of view.
///
/// This is deliberately *not* the task state: a task reaches `done` whether its
/// work succeeded or its run errored and was closed out, so the terminal run
/// status has to participate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PredecessorOutcome {
    /// Terminal and successful.
    Succeeded,
    /// Terminal, and its run recorded an error.
    Failed,
    /// Terminal by operator or policy decision, not by doing the work.
    Cancelled,
    /// Terminal because an upstream trigger rule skipped it.
    Skipped,
    /// Not terminal yet. Any rule that needs a complete picture must hold.
    Pending,
}

impl PredecessorOutcome {
    /// Whether the predecessor has settled. `Pending` is the only open state.
    pub fn is_terminal(self) -> bool {
        !matches!(self, PredecessorOutcome::Pending)
    }
}

/// Task states that the admission gate treats as settled.
///
/// Mirrors `FRONTIER_DEPENDENCY_GATE_SQL`; keep the two in step.
const SETTLED_TASK_STATES: [&str; 3] = ["done", "closed", "cancelled"];

/// Derive a predecessor's outcome from its task state and terminal run status.
///
/// `terminal_run_status` is `agent_runs.status` for the task's terminal run, or
/// `None` when no run was bound. A settled task with no run is treated as
/// succeeded — that is how operator-completed work with no agent execution
/// already flows through the gate.
///
/// Note `waiting` is *not* a success: it is this system's terminal
/// operator-handoff status, so a successor gated on `AllSuccess` must not
/// proceed on it.
pub fn derive_outcome(task_state: &str, terminal_run_status: Option<&str>) -> PredecessorOutcome {
    let state = task_state.trim().to_ascii_lowercase();
    if !SETTLED_TASK_STATES.contains(&state.as_str()) {
        return PredecessorOutcome::Pending;
    }
    if state == "cancelled" {
        return PredecessorOutcome::Cancelled;
    }
    match terminal_run_status
        .map(str::trim)
        .map(str::to_ascii_lowercase)
    {
        None => PredecessorOutcome::Succeeded,
        Some(status) => match status.as_str() {
            "success" => PredecessorOutcome::Succeeded,
            "error" => PredecessorOutcome::Failed,
            "cancelled" => PredecessorOutcome::Cancelled,
            // A terminal handoff is not a success. See the `waiting` semantics
            // note in the module docs.
            "waiting" => PredecessorOutcome::Failed,
            // running / settlement_pending / anything unrecognised: the task
            // row says settled but the run does not agree. Fail closed by
            // holding rather than guessing a success.
            _ => PredecessorOutcome::Pending,
        },
    }
}

// ── Trigger rules ────────────────────────────────────────────────────────────

/// How a step's predecessors gate it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerRule {
    /// Every predecessor is settled, however it settled. **This is today's
    /// behaviour** and the default, so adopting the policy changes nothing
    /// until a step opts into something stricter.
    #[default]
    AllDone,
    /// Every predecessor succeeded. Stricter than today: a cancelled or failed
    /// predecessor now skips the successor instead of releasing it.
    AllSuccess,
    /// Every predecessor is settled and none failed. Cancelled and skipped
    /// predecessors are tolerated.
    NoneFailed,
    /// At least one predecessor failed. Fires as soon as that is true, without
    /// waiting for the rest — this is the repair/compensation rule.
    OneFailed,
}

/// What the gate decided for a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateDecision {
    /// Run it.
    Admit,
    /// Not yet — some predecessor is still open.
    Hold,
    /// It will never run: the rule is unsatisfiable for this settled set.
    /// Recorded as *skipped*, never as failed.
    Skip,
}

impl TriggerRule {
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerRule::AllDone => "all_done",
            TriggerRule::AllSuccess => "all_success",
            TriggerRule::NoneFailed => "none_failed",
            TriggerRule::OneFailed => "one_failed",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "all_done" => Some(TriggerRule::AllDone),
            "all_success" => Some(TriggerRule::AllSuccess),
            "none_failed" => Some(TriggerRule::NoneFailed),
            "one_failed" => Some(TriggerRule::OneFailed),
            _ => None,
        }
    }

    /// Evaluate the rule over a step's predecessors.
    ///
    /// A step with no predecessors is admitted by every rule except
    /// [`TriggerRule::OneFailed`], which can never be satisfied and is skipped.
    pub fn evaluate(self, predecessors: &[PredecessorOutcome]) -> GateDecision {
        let any_pending = predecessors.iter().any(|outcome| !outcome.is_terminal());
        let any_failed = predecessors
            .iter()
            .any(|outcome| *outcome == PredecessorOutcome::Failed);

        match self {
            TriggerRule::AllDone => {
                if any_pending {
                    GateDecision::Hold
                } else {
                    GateDecision::Admit
                }
            }
            TriggerRule::AllSuccess => {
                // A settled non-success is decisive now; no need to wait for
                // the stragglers, the rule can never be satisfied.
                if predecessors.iter().any(|outcome| {
                    outcome.is_terminal() && *outcome != PredecessorOutcome::Succeeded
                }) {
                    GateDecision::Skip
                } else if any_pending {
                    GateDecision::Hold
                } else {
                    GateDecision::Admit
                }
            }
            TriggerRule::NoneFailed => {
                if any_failed {
                    GateDecision::Skip
                } else if any_pending {
                    GateDecision::Hold
                } else {
                    GateDecision::Admit
                }
            }
            TriggerRule::OneFailed => {
                if any_failed {
                    GateDecision::Admit
                } else if any_pending {
                    GateDecision::Hold
                } else {
                    GateDecision::Skip
                }
            }
        }
    }
}

// ── Failure classes ──────────────────────────────────────────────────────────

/// Why an attempt failed. Retry policy is expressed over these, not over raw
/// error strings, so "which failures are retryable" is a declaration rather
/// than a substring match at each call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    /// Transient infrastructure fault: connection reset, 5xx, lease lost.
    Transient,
    /// Provider or tool asked us to slow down.
    RateLimited,
    /// The attempt exceeded its own time bound.
    Timeout,
    /// Deterministic failure. Retrying runs the same code on the same input.
    Permanent,
    /// Refused by policy, governance, or a missing approval.
    Refused,
    /// Spend ceiling reached. Never retryable — retrying is the thing the
    /// ceiling exists to prevent.
    BudgetExhausted,
    /// Operator or supervisor cancelled the attempt.
    Cancelled,
}

impl FailureClass {
    /// The default retryable set when a policy does not name one.
    pub fn is_retryable_by_default(self) -> bool {
        matches!(
            self,
            FailureClass::Transient | FailureClass::RateLimited | FailureClass::Timeout
        )
    }

    /// Classes that must never be retried, whatever a policy declares.
    ///
    /// A policy that names these is not honoured: budget exhaustion and
    /// cancellation are hard stops, and honouring a step-level override would
    /// let a retry storm walk through the spend ceiling.
    pub fn is_hard_stop(self) -> bool {
        matches!(
            self,
            FailureClass::BudgetExhausted | FailureClass::Cancelled
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FailureClass::Transient => "transient",
            FailureClass::RateLimited => "rate_limited",
            FailureClass::Timeout => "timeout",
            FailureClass::Permanent => "permanent",
            FailureClass::Refused => "refused",
            FailureClass::BudgetExhausted => "budget_exhausted",
            FailureClass::Cancelled => "cancelled",
        }
    }
}

// ── Retry policy ─────────────────────────────────────────────────────────────

/// Spend state consulted before granting another attempt.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BudgetState {
    /// Micro-units already spent on this step across all attempts.
    pub spent_micros: i64,
    /// Hard ceiling in the same units, or `None` when uncapped.
    pub ceiling_micros: Option<i64>,
    /// Expected cost of one more attempt, used to refuse *before* overspending
    /// rather than detecting it afterwards.
    pub projected_attempt_micros: i64,
}

impl BudgetState {
    /// Whether one more attempt fits under the ceiling.
    pub fn admits_another_attempt(&self) -> bool {
        match self.ceiling_micros {
            None => true,
            Some(ceiling) => {
                self.spent_micros
                    .saturating_add(self.projected_attempt_micros)
                    <= ceiling
            }
        }
    }
}

/// A step's declared retry behaviour. Data, not code: it serializes, so the
/// operator surface can show it and an author can set it without a code change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// Total attempts including the first. `1` means "no retries".
    pub max_attempts: u32,
    pub initial_backoff_ms: u64,
    pub max_backoff_ms: u64,
    /// Growth factor per attempt. Values below 1.0 are clamped to 1.0 so a
    /// policy cannot declare a *shrinking* backoff.
    pub backoff_multiplier: f64,
    /// Which classes are retryable. `None` uses
    /// [`FailureClass::is_retryable_by_default`].
    pub retryable: Option<Vec<FailureClass>>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            initial_backoff_ms: 1_000,
            max_backoff_ms: 60_000,
            backoff_multiplier: 2.0,
            retryable: None,
        }
    }
}

/// What to do after a failed attempt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum AttemptDecision {
    Retry {
        /// 1-based number of the attempt about to be made.
        next_attempt: u32,
        backoff_ms: u64,
    },
    GiveUp {
        reason: GiveUpReason,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GiveUpReason {
    AttemptsExhausted,
    NotRetryable,
    HardStop,
    BudgetCeiling,
}

impl GiveUpReason {
    pub fn as_str(self) -> &'static str {
        match self {
            GiveUpReason::AttemptsExhausted => "attempts_exhausted",
            GiveUpReason::NotRetryable => "not_retryable",
            GiveUpReason::HardStop => "hard_stop",
            GiveUpReason::BudgetCeiling => "budget_ceiling",
        }
    }
}

impl RetryPolicy {
    pub fn is_retryable(&self, class: FailureClass) -> bool {
        if class.is_hard_stop() {
            return false;
        }
        match &self.retryable {
            None => class.is_retryable_by_default(),
            Some(classes) => classes.contains(&class),
        }
    }

    /// Backoff before the given 1-based attempt number.
    ///
    /// `attempt` 2 (the first retry) waits `initial_backoff_ms`; each later
    /// attempt multiplies, capped at `max_backoff_ms`. Saturating throughout so
    /// a large multiplier or attempt count cannot overflow into a small wait.
    pub fn backoff_for(&self, attempt: u32) -> u64 {
        if attempt <= 1 {
            return 0;
        }
        let multiplier = self.backoff_multiplier.max(1.0);
        let steps = attempt.saturating_sub(2);
        let mut backoff = self.initial_backoff_ms as f64;
        for _ in 0..steps {
            backoff *= multiplier;
            if backoff >= self.max_backoff_ms as f64 {
                return self.max_backoff_ms;
            }
        }
        if !backoff.is_finite() || backoff >= self.max_backoff_ms as f64 {
            self.max_backoff_ms
        } else {
            backoff as u64
        }
    }

    /// Decide what happens after attempt `attempt` (1-based) failed with
    /// `class`.
    ///
    /// The budget is checked **last and unconditionally**: a policy with
    /// attempts remaining and a retryable class still gives up when another
    /// attempt would breach the ceiling. That ordering is the point — it is
    /// what stops a retry storm from walking through the hard stop.
    pub fn decide(
        &self,
        attempt: u32,
        class: FailureClass,
        budget: Option<BudgetState>,
    ) -> AttemptDecision {
        if class.is_hard_stop() {
            return AttemptDecision::GiveUp {
                reason: GiveUpReason::HardStop,
            };
        }
        if !self.is_retryable(class) {
            return AttemptDecision::GiveUp {
                reason: GiveUpReason::NotRetryable,
            };
        }
        if attempt >= self.max_attempts {
            return AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted,
            };
        }
        if let Some(state) = budget {
            if !state.admits_another_attempt() {
                return AttemptDecision::GiveUp {
                    reason: GiveUpReason::BudgetCeiling,
                };
            }
        }
        let next_attempt = attempt.saturating_add(1);
        AttemptDecision::Retry {
            next_attempt,
            backoff_ms: self.backoff_for(next_attempt),
        }
    }
}

/// A step's complete declared policy.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepPolicy {
    #[serde(default)]
    pub trigger_rule: TriggerRule,
    #[serde(default)]
    pub retry: RetryPolicy,
}

// ── Event encoding ───────────────────────────────────────────────────────────

/// Separator between a step key and its attempt number in an attempt address.
const ATTEMPT_SEPARATOR: &str = "#attempt:";

/// One attempt's stable identity in the event stream.
///
/// `max_attempts` travels *with* the attempt instead of being read back from
/// the policy, because the policy is data an author can edit between attempts:
/// a row recording only "attempt 2" would silently re-render as "2 of 5" once
/// someone widened the ceiling. Carrying both keeps each row meaning what it
/// meant when it was written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRef {
    pub step_key: String,
    /// 1-based.
    pub attempt: u32,
    pub max_attempts: u32,
}

impl AttemptRef {
    /// `attempt` is clamped to at least 1 and `max_attempts` to at least
    /// `attempt`: "attempt 3 of 1" is not a state the stream should be able to
    /// express.
    pub fn new(step_key: impl Into<String>, attempt: u32, max_attempts: u32) -> Self {
        let attempt = attempt.max(1);
        Self {
            step_key: step_key.into(),
            attempt,
            max_attempts: max_attempts.max(attempt),
        }
    }

    /// Stable address for this attempt.
    ///
    /// The attempt number goes last and [`AttemptRef::parse_address`] splits on
    /// the *final* separator, so a step key that itself contains the separator
    /// is still addressed unambiguously rather than silently aliasing onto a
    /// different step's attempt.
    pub fn address(&self) -> String {
        format!(
            "step:{}{}{}",
            self.step_key, ATTEMPT_SEPARATOR, self.attempt
        )
    }

    /// Inverse of [`AttemptRef::address`], returning the step key and attempt.
    ///
    /// Fails closed on anything it did not produce: a missing prefix, an empty
    /// key, a non-numeric attempt, or attempt `0`, which is not 1-based.
    pub fn parse_address(address: &str) -> Option<(String, u32)> {
        let body = address.strip_prefix("step:")?;
        let (step_key, attempt) = body.rsplit_once(ATTEMPT_SEPARATOR)?;
        let attempt: u32 = attempt.parse().ok()?;
        if step_key.is_empty() || attempt == 0 {
            return None;
        }
        Some((step_key.to_string(), attempt))
    }

    /// Operator-facing "attempt 2 of 3".
    pub fn label(&self) -> String {
        format!("attempt {} of {}", self.attempt, self.max_attempts)
    }

    /// Whether the policy allows no further attempt after this one.
    pub fn is_final(&self) -> bool {
        self.attempt >= self.max_attempts
    }
}

/// Why a step was skipped.
///
/// A skip is a *decision*, not a failure, and this is what keeps the two apart
/// in the event stream: it carries no failure class at all, and it records the
/// rule plus the predecessor outcomes that made that rule unsatisfiable, so the
/// row explains itself without a join back to the DAG.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkipRecord {
    pub step_key: String,
    pub trigger_rule: TriggerRule,
    pub predecessors: Vec<PredecessorOutcome>,
}

impl SkipRecord {
    /// Build the record for a step the gate actually skipped.
    ///
    /// Returns `None` for any other decision, so an admitted or held step
    /// cannot be recorded as skipped: the record is derived from the rule and
    /// its inputs rather than asserted by the caller.
    pub fn for_decision(
        step_key: impl Into<String>,
        trigger_rule: TriggerRule,
        predecessors: &[PredecessorOutcome],
    ) -> Option<Self> {
        match trigger_rule.evaluate(predecessors) {
            GateDecision::Skip => Some(Self {
                step_key: step_key.into(),
                trigger_rule,
                predecessors: predecessors.to_vec(),
            }),
            GateDecision::Admit | GateDecision::Hold => None,
        }
    }
}

/// What the decision layer says belongs in `run_execution_events`.
///
/// Tagged by `event`, so a skip can never round-trip back as a failed attempt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum StepEvent {
    AttemptStarted {
        attempt: AttemptRef,
    },
    AttemptSucceeded {
        attempt: AttemptRef,
    },
    AttemptFailed {
        attempt: AttemptRef,
        class: FailureClass,
        decision: AttemptDecision,
    },
    Skipped(SkipRecord),
}

impl StepEvent {
    /// Stable value for the event row's `phase` column.
    pub fn phase(&self) -> &'static str {
        match self {
            StepEvent::AttemptStarted { .. } => "step_attempt_started",
            StepEvent::AttemptSucceeded { .. } => "step_attempt_succeeded",
            StepEvent::AttemptFailed { .. } => "step_attempt_failed",
            StepEvent::Skipped(_) => "step_skipped",
        }
    }

    pub fn step_key(&self) -> &str {
        match self {
            StepEvent::AttemptStarted { attempt }
            | StepEvent::AttemptSucceeded { attempt }
            | StepEvent::AttemptFailed { attempt, .. } => &attempt.step_key,
            StepEvent::Skipped(record) => &record.step_key,
        }
    }

    /// The attempt this event addresses, or `None` for a skip — a skipped step
    /// never ran, so it has no attempt to point at.
    pub fn attempt_ref(&self) -> Option<&AttemptRef> {
        match self {
            StepEvent::AttemptStarted { attempt }
            | StepEvent::AttemptSucceeded { attempt }
            | StepEvent::AttemptFailed { attempt, .. } => Some(attempt),
            StepEvent::Skipped(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── derive_outcome ───────────────────────────────────────────────────────

    #[test]
    fn unsettled_task_states_are_pending() {
        for state in [
            "open",
            "in_progress",
            "blocked",
            "waiting_admin",
            "close_pending",
        ] {
            assert_eq!(
                derive_outcome(state, Some("success")),
                PredecessorOutcome::Pending,
                "{state} must not settle the gate"
            );
        }
    }

    #[test]
    fn settled_task_without_a_run_counts_as_success() {
        assert_eq!(derive_outcome("done", None), PredecessorOutcome::Succeeded);
        assert_eq!(
            derive_outcome("closed", None),
            PredecessorOutcome::Succeeded
        );
    }

    #[test]
    fn cancelled_task_is_cancelled_regardless_of_run() {
        assert_eq!(
            derive_outcome("cancelled", Some("success")),
            PredecessorOutcome::Cancelled
        );
        assert_eq!(
            derive_outcome("cancelled", None),
            PredecessorOutcome::Cancelled
        );
    }

    #[test]
    fn run_status_decides_a_settled_task() {
        assert_eq!(
            derive_outcome("done", Some("success")),
            PredecessorOutcome::Succeeded
        );
        assert_eq!(
            derive_outcome("done", Some("error")),
            PredecessorOutcome::Failed
        );
        assert_eq!(
            derive_outcome("done", Some("cancelled")),
            PredecessorOutcome::Cancelled
        );
    }

    #[test]
    fn terminal_handoff_is_not_a_success() {
        // `waiting` is this system's terminal operator handoff. A successor
        // gated on AllSuccess must not proceed on it.
        assert_eq!(
            derive_outcome("done", Some("waiting")),
            PredecessorOutcome::Failed
        );
    }

    #[test]
    fn a_settled_task_with_a_live_run_holds_rather_than_guessing() {
        for status in ["running", "settlement_pending", "nonsense"] {
            assert_eq!(
                derive_outcome("done", Some(status)),
                PredecessorOutcome::Pending,
                "{status} must fail closed"
            );
        }
    }

    #[test]
    fn state_parsing_is_case_and_whitespace_insensitive() {
        assert_eq!(
            derive_outcome("  DONE ", Some(" SUCCESS ")),
            PredecessorOutcome::Succeeded
        );
    }

    // ── trigger rules ────────────────────────────────────────────────────────

    #[test]
    fn all_done_matches_todays_gate_including_cancelled_predecessors() {
        // FRONTIER_DEPENDENCY_GATE_SQL admits on done/closed/cancelled, so a
        // cancelled predecessor already releases its successor today.
        let settled = [
            PredecessorOutcome::Succeeded,
            PredecessorOutcome::Cancelled,
            PredecessorOutcome::Failed,
        ];
        assert_eq!(TriggerRule::AllDone.evaluate(&settled), GateDecision::Admit);
    }

    #[test]
    fn all_done_holds_while_any_predecessor_is_open() {
        let mixed = [PredecessorOutcome::Succeeded, PredecessorOutcome::Pending];
        assert_eq!(TriggerRule::AllDone.evaluate(&mixed), GateDecision::Hold);
    }

    #[test]
    fn all_success_skips_on_a_cancelled_predecessor() {
        // This is the behaviour change AllSuccess buys, and why it is opt-in.
        let outcomes = [PredecessorOutcome::Succeeded, PredecessorOutcome::Cancelled];
        assert_eq!(
            TriggerRule::AllSuccess.evaluate(&outcomes),
            GateDecision::Skip
        );
        assert_eq!(
            TriggerRule::AllDone.evaluate(&outcomes),
            GateDecision::Admit
        );
    }

    #[test]
    fn all_success_decides_early_without_waiting_for_stragglers() {
        let outcomes = [PredecessorOutcome::Failed, PredecessorOutcome::Pending];
        assert_eq!(
            TriggerRule::AllSuccess.evaluate(&outcomes),
            GateDecision::Skip
        );
    }

    #[test]
    fn all_success_admits_only_when_every_predecessor_succeeded() {
        let outcomes = [PredecessorOutcome::Succeeded, PredecessorOutcome::Succeeded];
        assert_eq!(
            TriggerRule::AllSuccess.evaluate(&outcomes),
            GateDecision::Admit
        );
    }

    #[test]
    fn none_failed_tolerates_cancelled_and_skipped_but_not_failed() {
        let tolerated = [PredecessorOutcome::Cancelled, PredecessorOutcome::Skipped];
        assert_eq!(
            TriggerRule::NoneFailed.evaluate(&tolerated),
            GateDecision::Admit
        );

        let failed = [PredecessorOutcome::Succeeded, PredecessorOutcome::Failed];
        assert_eq!(
            TriggerRule::NoneFailed.evaluate(&failed),
            GateDecision::Skip
        );
    }

    #[test]
    fn none_failed_holds_while_open_even_if_nothing_failed_yet() {
        let mixed = [PredecessorOutcome::Succeeded, PredecessorOutcome::Pending];
        assert_eq!(TriggerRule::NoneFailed.evaluate(&mixed), GateDecision::Hold);
    }

    #[test]
    fn one_failed_fires_immediately_without_waiting() {
        let mixed = [PredecessorOutcome::Failed, PredecessorOutcome::Pending];
        assert_eq!(TriggerRule::OneFailed.evaluate(&mixed), GateDecision::Admit);
    }

    #[test]
    fn one_failed_skips_when_everything_settled_without_failure() {
        let clean = [PredecessorOutcome::Succeeded, PredecessorOutcome::Cancelled];
        assert_eq!(TriggerRule::OneFailed.evaluate(&clean), GateDecision::Skip);
    }

    #[test]
    fn one_failed_holds_while_a_failure_is_still_possible() {
        let open = [PredecessorOutcome::Succeeded, PredecessorOutcome::Pending];
        assert_eq!(TriggerRule::OneFailed.evaluate(&open), GateDecision::Hold);
    }

    #[test]
    fn a_step_with_no_predecessors_runs_unless_it_needs_a_failure() {
        assert_eq!(TriggerRule::AllDone.evaluate(&[]), GateDecision::Admit);
        assert_eq!(TriggerRule::AllSuccess.evaluate(&[]), GateDecision::Admit);
        assert_eq!(TriggerRule::NoneFailed.evaluate(&[]), GateDecision::Admit);
        assert_eq!(TriggerRule::OneFailed.evaluate(&[]), GateDecision::Skip);
    }

    #[test]
    fn the_default_rule_is_todays_behaviour() {
        assert_eq!(TriggerRule::default(), TriggerRule::AllDone);
    }

    #[test]
    fn trigger_rules_round_trip_through_their_wire_names() {
        for rule in [
            TriggerRule::AllDone,
            TriggerRule::AllSuccess,
            TriggerRule::NoneFailed,
            TriggerRule::OneFailed,
        ] {
            assert_eq!(TriggerRule::parse(rule.as_str()), Some(rule));
        }
        assert_eq!(
            TriggerRule::parse("  ALL_SUCCESS "),
            Some(TriggerRule::AllSuccess)
        );
        assert_eq!(TriggerRule::parse("sometimes"), None);
    }

    // ── retry policy ─────────────────────────────────────────────────────────

    fn policy(max_attempts: u32) -> RetryPolicy {
        RetryPolicy {
            max_attempts,
            initial_backoff_ms: 100,
            max_backoff_ms: 1_000,
            backoff_multiplier: 2.0,
            retryable: None,
        }
    }

    #[test]
    fn the_default_policy_does_not_retry() {
        assert_eq!(RetryPolicy::default().max_attempts, 1);
        assert!(matches!(
            RetryPolicy::default().decide(1, FailureClass::Transient, None),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted
            }
        ));
    }

    #[test]
    fn transient_failures_retry_with_growing_backoff() {
        let p = policy(4);
        assert_eq!(
            p.decide(1, FailureClass::Transient, None),
            AttemptDecision::Retry {
                next_attempt: 2,
                backoff_ms: 100
            }
        );
        assert_eq!(
            p.decide(2, FailureClass::Transient, None),
            AttemptDecision::Retry {
                next_attempt: 3,
                backoff_ms: 200
            }
        );
        assert_eq!(
            p.decide(3, FailureClass::Transient, None),
            AttemptDecision::Retry {
                next_attempt: 4,
                backoff_ms: 400
            }
        );
    }

    #[test]
    fn attempts_are_exhausted_at_max_attempts() {
        let p = policy(3);
        assert!(matches!(
            p.decide(3, FailureClass::Transient, None),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted
            }
        ));
    }

    #[test]
    fn backoff_is_capped() {
        let p = RetryPolicy {
            max_attempts: 40,
            initial_backoff_ms: 100,
            max_backoff_ms: 1_000,
            backoff_multiplier: 10.0,
            retryable: None,
        };
        assert_eq!(p.backoff_for(2), 100);
        assert_eq!(p.backoff_for(3), 1_000);
        assert_eq!(p.backoff_for(30), 1_000);
    }

    #[test]
    fn a_shrinking_multiplier_cannot_be_declared() {
        let p = RetryPolicy {
            backoff_multiplier: 0.1,
            ..policy(5)
        };
        assert_eq!(p.backoff_for(2), 100);
        assert_eq!(p.backoff_for(3), 100, "backoff must never shrink");
    }

    #[test]
    fn the_first_attempt_never_waits() {
        assert_eq!(policy(3).backoff_for(1), 0);
        assert_eq!(policy(3).backoff_for(0), 0);
    }

    #[test]
    fn permanent_and_refused_failures_do_not_retry_by_default() {
        let p = policy(5);
        for class in [FailureClass::Permanent, FailureClass::Refused] {
            assert!(matches!(
                p.decide(1, class, None),
                AttemptDecision::GiveUp {
                    reason: GiveUpReason::NotRetryable
                }
            ));
        }
    }

    #[test]
    fn a_policy_can_widen_the_retryable_set() {
        let p = RetryPolicy {
            retryable: Some(vec![FailureClass::Permanent]),
            ..policy(3)
        };
        assert!(matches!(
            p.decide(1, FailureClass::Permanent, None),
            AttemptDecision::Retry { .. }
        ));
        // ...but widening one class does not implicitly keep the defaults.
        assert!(matches!(
            p.decide(1, FailureClass::Transient, None),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::NotRetryable
            }
        ));
    }

    #[test]
    fn hard_stops_cannot_be_overridden_by_a_policy() {
        let reckless = RetryPolicy {
            max_attempts: 100,
            retryable: Some(vec![FailureClass::BudgetExhausted, FailureClass::Cancelled]),
            ..policy(100)
        };
        for class in [FailureClass::BudgetExhausted, FailureClass::Cancelled] {
            assert!(
                matches!(
                    reckless.decide(1, class, None),
                    AttemptDecision::GiveUp {
                        reason: GiveUpReason::HardStop
                    }
                ),
                "{class:?} must be a hard stop even when a policy names it"
            );
            assert!(!reckless.is_retryable(class));
        }
    }

    // ── budget interaction ───────────────────────────────────────────────────

    #[test]
    fn a_retry_storm_cannot_walk_through_the_ceiling() {
        let p = policy(100);
        let nearly_spent = BudgetState {
            spent_micros: 995,
            ceiling_micros: Some(1_000),
            projected_attempt_micros: 10,
        };
        assert!(matches!(
            p.decide(1, FailureClass::Transient, Some(nearly_spent)),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::BudgetCeiling
            }
        ));
    }

    #[test]
    fn an_attempt_that_exactly_fits_is_allowed() {
        let p = policy(100);
        let exact = BudgetState {
            spent_micros: 990,
            ceiling_micros: Some(1_000),
            projected_attempt_micros: 10,
        };
        assert!(exact.admits_another_attempt());
        assert!(matches!(
            p.decide(1, FailureClass::Transient, Some(exact)),
            AttemptDecision::Retry { .. }
        ));
    }

    #[test]
    fn an_uncapped_budget_never_refuses() {
        let uncapped = BudgetState {
            spent_micros: i64::MAX,
            ceiling_micros: None,
            projected_attempt_micros: i64::MAX,
        };
        assert!(uncapped.admits_another_attempt());
    }

    #[test]
    fn budget_arithmetic_saturates_rather_than_overflowing() {
        let huge = BudgetState {
            spent_micros: i64::MAX,
            ceiling_micros: Some(i64::MAX),
            projected_attempt_micros: i64::MAX,
        };
        // Saturating add pins at i64::MAX, which is <= the ceiling, so this is
        // admitted rather than wrapping negative and admitting by accident.
        assert!(huge.admits_another_attempt());
    }

    #[test]
    fn the_budget_check_outranks_remaining_attempts() {
        // Attempts remaining and a retryable class are not enough on their own.
        let p = policy(100);
        let over = BudgetState {
            spent_micros: 2_000,
            ceiling_micros: Some(1_000),
            projected_attempt_micros: 1,
        };
        assert!(matches!(
            p.decide(1, FailureClass::Transient, Some(over)),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::BudgetCeiling
            }
        ));
    }

    // ── policy is data ───────────────────────────────────────────────────────

    #[test]
    fn a_step_policy_round_trips_through_json() {
        let policy = StepPolicy {
            trigger_rule: TriggerRule::NoneFailed,
            retry: RetryPolicy {
                max_attempts: 5,
                initial_backoff_ms: 250,
                max_backoff_ms: 30_000,
                backoff_multiplier: 3.0,
                retryable: Some(vec![FailureClass::Transient, FailureClass::Timeout]),
            },
        };
        let encoded = serde_json::to_string(&policy).expect("serialize");
        let decoded: StepPolicy = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, policy);
        assert!(encoded.contains("none_failed"));
        assert!(encoded.contains("rate_limited") || encoded.contains("transient"));
    }

    #[test]
    fn an_empty_policy_document_decodes_to_todays_behaviour() {
        let decoded: StepPolicy = serde_json::from_str("{}").expect("deserialize");
        assert_eq!(decoded.trigger_rule, TriggerRule::AllDone);
        assert_eq!(decoded.retry.max_attempts, 1);
    }

    #[test]
    fn decisions_serialize_with_a_readable_tag() {
        let encoded = serde_json::to_string(&AttemptDecision::GiveUp {
            reason: GiveUpReason::BudgetCeiling,
        })
        .expect("serialize");
        assert!(encoded.contains("give_up"), "{encoded}");
        assert!(encoded.contains("budget_ceiling"), "{encoded}");
    }

    #[test]
    fn gate_decisions_serialize_for_the_event_stream() {
        assert_eq!(
            serde_json::to_string(&GateDecision::Skip).expect("serialize"),
            "\"skip\""
        );
    }

    // ── Event encoding ───────────────────────────────────────────────────────

    #[test]
    fn an_attempt_address_round_trips() {
        let attempt = AttemptRef::new("plan.research", 2, 3);
        assert_eq!(attempt.address(), "step:plan.research#attempt:2");
        assert_eq!(
            AttemptRef::parse_address(&attempt.address()),
            Some(("plan.research".to_string(), 2))
        );
    }

    #[test]
    fn an_attempt_address_is_unambiguous_when_the_key_contains_the_separator() {
        // A step key that looks like an address must not alias onto another
        // step's attempt: splitting on the *last* separator is what prevents it.
        let hostile = AttemptRef::new("weird#attempt:9", 2, 5);
        let (step_key, attempt) = AttemptRef::parse_address(&hostile.address()).expect("parses");
        assert_eq!(step_key, "weird#attempt:9");
        assert_eq!(attempt, 2);
    }

    #[test]
    fn parse_address_fails_closed_on_anything_it_did_not_produce() {
        for junk in [
            "plan.research#attempt:2", // no prefix
            "step:plan.research",      // no attempt
            "step:#attempt:2",         // empty key
            "step:plan#attempt:0",     // attempts are 1-based
            "step:plan#attempt:two",   // not a number
            "step:plan#attempt:-1",    // not a u32
        ] {
            assert_eq!(AttemptRef::parse_address(junk), None, "{junk}");
        }
    }

    #[test]
    fn an_attempt_renders_n_of_m_for_the_operator() {
        assert_eq!(AttemptRef::new("s", 2, 3).label(), "attempt 2 of 3");
        assert!(!AttemptRef::new("s", 2, 3).is_final());
        assert!(AttemptRef::new("s", 3, 3).is_final());
    }

    #[test]
    fn an_attempt_cannot_exceed_its_own_ceiling() {
        // "attempt 3 of 1" is not a state the event stream should express.
        let widened = AttemptRef::new("s", 3, 1);
        assert_eq!(widened.max_attempts, 3);
        assert_eq!(widened.label(), "attempt 3 of 3");
        // Nor is attempt 0: attempts are 1-based.
        assert_eq!(AttemptRef::new("s", 0, 0).attempt, 1);
    }

    #[test]
    fn a_skip_record_is_only_built_for_an_actual_skip() {
        // AllSuccess with a failed predecessor is unsatisfiable -> skip.
        let skipped =
            SkipRecord::for_decision("s", TriggerRule::AllSuccess, &[PredecessorOutcome::Failed]);
        assert!(skipped.is_some());

        // The same predecessors under today's default rule are admitted, and an
        // admitted step must not be recordable as skipped.
        assert_eq!(
            TriggerRule::AllDone.evaluate(&[PredecessorOutcome::Failed]),
            GateDecision::Admit
        );
        assert_eq!(
            SkipRecord::for_decision("s", TriggerRule::AllDone, &[PredecessorOutcome::Failed]),
            None
        );
        // Nor may a step still waiting on a predecessor.
        assert_eq!(
            SkipRecord::for_decision("s", TriggerRule::AllSuccess, &[PredecessorOutcome::Pending]),
            None
        );
    }

    #[test]
    fn a_skip_is_distinguishable_from_a_failure_in_the_event_stream() {
        let skip = StepEvent::Skipped(
            SkipRecord::for_decision("s", TriggerRule::AllSuccess, &[PredecessorOutcome::Failed])
                .expect("skip"),
        );
        let encoded = serde_json::to_string(&skip).expect("serialize");
        assert!(encoded.contains("\"event\":\"skipped\""), "{encoded}");
        // The decisive property: a skip carries no failure class at all, so it
        // cannot be read back as a failed attempt.
        assert!(!encoded.contains("class"), "{encoded}");
        assert_eq!(skip.phase(), "step_skipped");
        assert_eq!(skip.attempt_ref(), None);
    }

    #[test]
    fn step_events_round_trip_through_json() {
        let events = vec![
            StepEvent::AttemptStarted {
                attempt: AttemptRef::new("s", 1, 3),
            },
            StepEvent::AttemptSucceeded {
                attempt: AttemptRef::new("s", 2, 3),
            },
            StepEvent::AttemptFailed {
                attempt: AttemptRef::new("s", 2, 3),
                class: FailureClass::Transient,
                decision: AttemptDecision::Retry {
                    next_attempt: 3,
                    backoff_ms: 2_000,
                },
            },
            StepEvent::Skipped(
                SkipRecord::for_decision(
                    "s",
                    TriggerRule::NoneFailed,
                    &[PredecessorOutcome::Succeeded, PredecessorOutcome::Failed],
                )
                .expect("skip"),
            ),
        ];
        for event in events {
            let encoded = serde_json::to_string(&event).expect("serialize");
            let decoded: StepEvent = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded, event, "{encoded}");
            assert_eq!(decoded.step_key(), "s");
        }
    }

    #[test]
    fn event_phases_are_stable_wire_values() {
        // These land in run_execution_events.phase; renaming one silently
        // orphans every row already written under the old value.
        assert_eq!(
            StepEvent::AttemptStarted {
                attempt: AttemptRef::new("s", 1, 1)
            }
            .phase(),
            "step_attempt_started"
        );
        assert_eq!(
            StepEvent::AttemptSucceeded {
                attempt: AttemptRef::new("s", 1, 1)
            }
            .phase(),
            "step_attempt_succeeded"
        );
        assert_eq!(
            StepEvent::AttemptFailed {
                attempt: AttemptRef::new("s", 1, 1),
                class: FailureClass::Transient,
                decision: AttemptDecision::GiveUp {
                    reason: GiveUpReason::AttemptsExhausted
                },
            }
            .phase(),
            "step_attempt_failed"
        );
    }

    #[test]
    fn every_attempt_of_a_retry_sequence_is_individually_addressable() {
        // The point of criterion "attempt N of M": drive a policy to exhaustion
        // and confirm each attempt has its own distinct, parseable address.
        let policy = RetryPolicy {
            max_attempts: 3,
            ..RetryPolicy::default()
        };
        let mut addresses = Vec::new();
        let mut attempt = 1;
        loop {
            addresses.push(AttemptRef::new("s", attempt, policy.max_attempts).address());
            match policy.decide(attempt, FailureClass::Transient, None) {
                AttemptDecision::Retry { next_attempt, .. } => attempt = next_attempt,
                AttemptDecision::GiveUp { reason } => {
                    assert_eq!(reason, GiveUpReason::AttemptsExhausted);
                    break;
                }
            }
        }
        assert_eq!(
            addresses,
            vec![
                "step:s#attempt:1".to_string(),
                "step:s#attempt:2".to_string(),
                "step:s#attempt:3".to_string(),
            ]
        );
        let mut unique = addresses.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), addresses.len(), "addresses must be distinct");
    }
}
