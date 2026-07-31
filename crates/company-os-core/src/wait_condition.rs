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
//! Deliberately **not** here, because it changes the run state machine and
//! needs operator sign-off first:
//!
//! - the `run_wait_conditions` table and its migration
//! - the new `deferred` run status (see below)
//! - the poller loop, slot release, and the park/resume event writes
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
}

impl WaitPredicateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WaitPredicateKind::TaskReachesState => "task_reaches_state",
            WaitPredicateKind::HttpProbe => "http_probe",
            WaitPredicateKind::WorkspaceArtifact => "workspace_artifact",
            WaitPredicateKind::HumanApproval => "human_approval",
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
            WaitConditionError::DeadlineMissing => write!(f, "a wait condition requires a deadline"),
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
        ] {
            assert_eq!(WaitPredicateKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(WaitPredicateKind::parse("  HTTP_PROBE "), Some(WaitPredicateKind::HttpProbe));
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
}
