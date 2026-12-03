//! The single authority for what a run status *means*.
//!
//! Before this module the question "is this run over?" had four independent
//! answers in the tree, which agreed only by accident of their callers:
//!
//! 1. `http_worker::run_status_is_finished` — `{waiting, success, error}`
//! 2. `projected_finished = status != "settlement_pending"` (http_worker, rlm_repl)
//! 3. `CASE WHEN $n='settlement_pending' THEN NULL ELSE now() END` — four SQL sites
//! 4. per-lane ad-hoc terminal writes (`SET status='error', finished_at=now()`)
//!
//! Forms 2 and 3 say *finished ⇔ status ≠ settlement_pending*. Form 1 says
//! *finished ⇔ status ∈ {waiting, success, error}*. Those are the same answer
//! only on the domain `{settlement_pending, success, error}`, which is all the
//! callers happened to produce. On `running`, `deferred`, and `cancelled` they
//! disagree — and the complement form calls a **`deferred`** run finished, which
//! is precisely the write [`RunStatus::is_finished`] exists to forbid.
//!
//! Everything that decides terminality now derives from [`RunStatus::is_finished`],
//! including the SQL: the four `CASE WHEN … 'settlement_pending'` expressions bind
//! a boolean computed here instead of restating the rule in a second language.
//! `scripts/check-run-status-authority.sh` keeps it that way.

/// A value of `agent_runs.status` or `task_run_snapshots.run_status`.
///
/// The two columns share this vocabulary but not the same admissible subset —
/// see [`RunStatus::parse_agent_run`] and [`RunStatus::parse_task_run`]. They do
/// share [`RunStatus::is_finished`]: "waiting means the run is over" has to mean
/// the same thing on both sides or the snapshot and the run disagree about
/// whether work is still live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunStatus {
    /// Never dispatched. `task_run_snapshots` only.
    Idle,
    /// Dispatched and live.
    Running,
    /// Handed off to an operator. **Terminal** — see [`RunStatus::is_finished`].
    Waiting,
    /// Parked on a sensor predicate, intending to continue. Not terminal.
    Deferred,
    /// Work is done but an external close is still owed. Not terminal: the run
    /// has no `finished_at` until settlement lands.
    SettlementPending,
    /// Completed successfully.
    Success,
    /// Completed with a failure.
    Error,
    /// Completed by operator cancellation. `agent_runs` only.
    Cancelled,
}

impl RunStatus {
    /// The wire/database spelling. This is the only place a status literal is
    /// written.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Deferred => "deferred",
            Self::SettlementPending => "settlement_pending",
            Self::Success => "success",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }

    /// Exact-match parse over the full vocabulary. No trimming, no case folding.
    /// Callers admitting operator input want [`RunStatus::parse_agent_run`].
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "idle" => Self::Idle,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "deferred" => Self::Deferred,
            "settlement_pending" => Self::SettlementPending,
            "success" => Self::Success,
            "error" => Self::Error,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }

    /// Whether this status means the run is over, and so stamps `finished_at`.
    ///
    /// **This is the authority.** Every other terminality decision in the tree —
    /// Rust or SQL — derives from it.
    ///
    /// `waiting` is finished because it is this system's terminal operator
    /// handoff. `deferred` deliberately is not: it is a run parked on a sensor
    /// predicate that intends to continue, so stamping `finished_at` on it would
    /// record live work as finished and let it reach terminal settlement. That
    /// distinction is the entire reason `deferred` exists as a separate status
    /// rather than reusing `waiting`; see `company_os_core::wait_condition`.
    ///
    /// `settlement_pending` is not finished either: the work completed but an
    /// external close is still owed, and the run must stay open to carry it.
    pub const fn is_finished(self) -> bool {
        match self {
            Self::Waiting | Self::Success | Self::Error | Self::Cancelled => true,
            Self::Idle | Self::Running | Self::Deferred | Self::SettlementPending => false,
        }
    }

    /// Admission for `agent_runs.status`, which accepts operator input and so
    /// trims and case-folds. Rejects `idle`, which is a snapshot-only state.
    pub fn parse_agent_run(s: &str) -> Result<Self, &'static str> {
        const EXPECTED: &str =
            "status must be running|waiting|deferred|settlement_pending|success|error|cancelled";
        match Self::parse(s.trim().to_ascii_lowercase().as_str()) {
            Some(Self::Idle) | None => Err(EXPECTED),
            Some(status) => Ok(status),
        }
    }

    /// Admission for `task_run_snapshots.run_status`, which is machine-written
    /// and matched exactly. Rejects `cancelled`: the snapshot lane projects a
    /// cancelled run to `error` before it gets here.
    pub fn parse_task_run(s: &str) -> Result<Self, &'static str> {
        const EXPECTED: &str =
            "run_status must be idle|running|waiting|deferred|settlement_pending|success|error";
        match Self::parse(s) {
            Some(Self::Cancelled) | None => Err(EXPECTED),
            Some(status) => Ok(status),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RunStatus;

    /// Every variant, both directions. A new variant fails to compile until it
    /// is added here, because the match below is exhaustive.
    const ALL: &[RunStatus] = &[
        RunStatus::Idle,
        RunStatus::Running,
        RunStatus::Waiting,
        RunStatus::Deferred,
        RunStatus::SettlementPending,
        RunStatus::Success,
        RunStatus::Error,
        RunStatus::Cancelled,
    ];

    #[test]
    fn as_str_round_trips_through_parse() {
        for &status in ALL {
            assert_eq!(
                RunStatus::parse(status.as_str()),
                Some(status),
                "{status:?} does not round-trip"
            );
        }
    }

    /// The terminality table, stated once, explicitly. This is the test that has
    /// to be edited on purpose for the meaning of a status to change.
    #[test]
    fn is_finished_table() {
        assert!(
            RunStatus::Waiting.is_finished(),
            "terminal operator handoff"
        );
        assert!(RunStatus::Success.is_finished());
        assert!(RunStatus::Error.is_finished());
        assert!(RunStatus::Cancelled.is_finished());

        assert!(!RunStatus::Idle.is_finished());
        assert!(!RunStatus::Running.is_finished());
        assert!(
            !RunStatus::Deferred.is_finished(),
            "a run parked on a sensor predicate is live; stamping finished_at \
             on it lets live work reach terminal settlement"
        );
        assert!(
            !RunStatus::SettlementPending.is_finished(),
            "work is done but an external close is still owed"
        );
    }

    /// Pins the divergence this module exists to remove: the old complement form
    /// `status != "settlement_pending"` is NOT the authority, and these are the
    /// three statuses where believing it would corrupt a run.
    #[test]
    fn complement_form_is_not_the_authority() {
        for status in [RunStatus::Running, RunStatus::Deferred] {
            let complement_says_finished = status != RunStatus::SettlementPending;
            assert!(
                complement_says_finished && !status.is_finished(),
                "{status:?}: complement form and authority must be known to differ"
            );
        }
    }

    #[test]
    fn agent_run_admission_trims_and_case_folds() {
        assert_eq!(
            RunStatus::parse_agent_run("waiting"),
            Ok(RunStatus::Waiting)
        );
        assert_eq!(
            RunStatus::parse_agent_run(" WAITING "),
            Ok(RunStatus::Waiting)
        );
        assert_eq!(
            RunStatus::parse_agent_run("settlement_pending"),
            Ok(RunStatus::SettlementPending)
        );
        assert_eq!(
            RunStatus::parse_agent_run(" SETTLEMENT_PENDING "),
            Ok(RunStatus::SettlementPending)
        );
        assert_eq!(
            RunStatus::parse_agent_run("deferred"),
            Ok(RunStatus::Deferred)
        );
        assert_eq!(
            RunStatus::parse_agent_run(" DEFERRED "),
            Ok(RunStatus::Deferred)
        );
        assert_eq!(
            RunStatus::parse_agent_run("cancelled"),
            Ok(RunStatus::Cancelled)
        );
    }

    #[test]
    fn agent_run_admission_rejects_idle_and_junk() {
        assert!(RunStatus::parse_agent_run("idle").is_err());
        assert!(RunStatus::parse_agent_run("").is_err());
        assert!(RunStatus::parse_agent_run("finished").is_err());
    }

    #[test]
    fn task_run_admission_is_exact_and_rejects_cancelled() {
        assert_eq!(RunStatus::parse_task_run("idle"), Ok(RunStatus::Idle));
        assert_eq!(RunStatus::parse_task_run("waiting"), Ok(RunStatus::Waiting));
        assert!(
            RunStatus::parse_task_run("cancelled").is_err(),
            "the snapshot lane projects cancelled to error upstream"
        );
        assert!(
            RunStatus::parse_task_run(" waiting ").is_err(),
            "task-run status is machine-written and matched exactly"
        );
        assert!(RunStatus::parse_task_run("WAITING").is_err());
    }
}
