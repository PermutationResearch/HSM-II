//! The single authority for what a task state *means* and which transitions
//! are legal.
//!
//! Before this module `tasks.state` was free text at the database and a
//! string literal at every writer: twenty-plus files wrote `SET state='…'`
//! directly, four subsystems each carried their own private transition guard,
//! and `hsm_core::TaskState` did not even name `close_pending`, which the
//! worker lane writes on every linked success. The vocabulary below is what
//! the tree actually writes (audited against `src/` and a live database on
//! 2026-09-01); migration `20260901040000` closes it at the database.
//!
//! Two things live here and nowhere else:
//!
//! 1. The vocabulary ([`TaskState`]) and its terminality
//!    ([`TaskState::is_terminal`]).
//! 2. The transition table ([`TaskState::can_transition_to`]) and the one
//!    fenced write that applies it ([`transition_tx`]).
//!
//! `scripts/check-task-state-authority.sh` ratchets the count of raw
//! `SET state='…'` writers on `tasks` outside this module downward. Existing
//! writers are migrated as they are touched; new writers go through
//! [`transition_tx`].

use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// A value of `tasks.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Not claimed. The only state auto-dispatch will pick up.
    Open,
    /// Claimed and being executed by a run.
    InProgress,
    /// Waiting on a dependency; not dispatchable.
    Blocked,
    /// Handed to a human. The dead-letter landing state.
    WaitingAdmin,
    /// Work finished but an external close (Beads) is still owed. Live.
    ClosePending,
    /// Finished. Terminal.
    Done,
    /// Finished and externally closed. Terminal.
    Closed,
    /// Abandoned. Terminal.
    Cancelled,
}

impl TaskState {
    /// The wire/database spelling. This is the only place a literal is
    /// written.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::WaitingAdmin => "waiting_admin",
            Self::ClosePending => "close_pending",
            Self::Done => "done",
            Self::Closed => "closed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Exact-match parse. No trimming, no case folding: the column is
    /// machine-written.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "open" => Self::Open,
            "in_progress" => Self::InProgress,
            "blocked" => Self::Blocked,
            "waiting_admin" => Self::WaitingAdmin,
            "close_pending" => Self::ClosePending,
            "done" => Self::Done,
            "closed" => Self::Closed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }

    /// Every state, for exhaustive tests and the CHECK-constraint mirror.
    pub const ALL: [Self; 8] = [
        Self::Open,
        Self::InProgress,
        Self::Blocked,
        Self::WaitingAdmin,
        Self::ClosePending,
        Self::Done,
        Self::Closed,
        Self::Cancelled,
    ];

    /// Whether the task is over. `close_pending` is deliberately not
    /// terminal: the work is done but the run stays open until the external
    /// close lands, exactly like `RunStatus::SettlementPending`.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Closed | Self::Cancelled)
    }

    /// Whether a scheduler may claim the task.
    pub const fn is_dispatchable(self) -> bool {
        matches!(self, Self::Open)
    }

    /// The transition table. Stated once, positively: anything not listed is
    /// refused. Reopening a terminal task is a governed operation
    /// (`task_terminal_settlement`) and is listed here as the only exit from
    /// `done`/`closed`; `cancelled` has no exit.
    pub const fn can_transition_to(self, to: Self) -> bool {
        use TaskState::*;
        match (self, to) {
            // Claiming and releasing.
            (Open, InProgress) | (InProgress, Open) => true,
            // Parking and unparking.
            (Open, Blocked) | (InProgress, Blocked) | (Blocked, Open) => true,
            (Open, WaitingAdmin) | (InProgress, WaitingAdmin) | (WaitingAdmin, Open) => true,
            (WaitingAdmin, InProgress) | (Blocked, InProgress) => true,
            // Finishing.
            (InProgress, Done) | (InProgress, ClosePending) => true,
            (ClosePending, Done) | (ClosePending, Closed) | (Done, Closed) => true,
            // The external close was refused: back to live work.
            (ClosePending, Open) | (ClosePending, InProgress) => true,
            // Abandoning from any live state.
            (Open, Cancelled)
            | (InProgress, Cancelled)
            | (Blocked, Cancelled)
            | (WaitingAdmin, Cancelled)
            | (ClosePending, Cancelled) => true,
            // Governed reopen.
            (Done, Open) | (Closed, Open) => true,
            _ => false,
        }
    }
}

impl std::fmt::Display for TaskState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a transition did not happen. Every variant is a refusal: the row was
/// not written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionRefusal {
    /// No task with this id in this company.
    NotFound,
    /// The row holds a state this module does not know. The CHECK constraint
    /// makes this unreachable on a migrated database; kept so an unmigrated
    /// one fails loudly instead of writing.
    UnknownState(String),
    /// The table forbids `from -> to`.
    NotAllowed { from: TaskState, to: TaskState },
    /// The caller demanded a specific `from` and the row was elsewhere.
    Unexpected {
        expected: TaskState,
        actual: TaskState,
    },
}

impl std::fmt::Display for TransitionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "task not found"),
            Self::UnknownState(state) => write!(f, "task holds unknown state {state:?}"),
            Self::NotAllowed { from, to } => {
                write!(f, "task transition {from} -> {to} is not allowed")
            }
            Self::Unexpected { expected, actual } => {
                write!(f, "task is {actual}, expected {expected}")
            }
        }
    }
}

impl std::error::Error for TransitionRefusal {}

/// A transition that either happened or was refused; database failure is a
/// separate axis.
#[derive(Debug)]
pub enum TransitionError {
    Refused(TransitionRefusal),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for TransitionError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl std::fmt::Display for TransitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::Database(error) => write!(f, "task transition failed: {error}"),
        }
    }
}

impl std::error::Error for TransitionError {}

impl TransitionError {
    /// For callers whose contract is `sqlx::Error`: a refusal becomes a
    /// protocol error naming the refused transition, so it surfaces instead
    /// of being swallowed as "0 rows affected".
    pub fn into_sqlx(self) -> sqlx::Error {
        match self {
            Self::Database(error) => error,
            Self::Refused(refusal) => {
                sqlx::Error::Protocol(format!("task transition refused: {refusal}"))
            }
        }
    }
}

impl From<TransitionError> for sqlx::Error {
    fn from(error: TransitionError) -> Self {
        error.into_sqlx()
    }
}

/// The applied transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppliedTransition {
    pub from: TaskState,
    pub to: TaskState,
}

/// Move a task from its current state to `to`, refusing anything the table
/// forbids. Locks the task row first so the read and the write see the same
/// state, and so this write follows the tree's task-before-run lock order.
///
/// `expected_from` pins the caller's belief about the current state; a
/// mismatch is refused rather than silently re-based. Pass `None` to accept
/// any allowed source state.
///
/// The task-state event ledger trigger (`migration 20260809100000`) records
/// the transition; `reason` is the operator-facing explanation it stores.
pub async fn transition_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    expected_from: Option<TaskState>,
    to: TaskState,
    actor: &str,
    reason: &str,
) -> Result<AppliedTransition, TransitionError> {
    apply_change_tx(
        tx,
        task_id,
        company_id,
        TaskChange::State { expected_from, to },
        actor,
        reason,
    )
    .await?
    .ok_or(TransitionError::Refused(TransitionRefusal::NotFound))
}

/// Changes whose lease, human hold, or terminal run must move with the state.
/// Each variant fixes the allowed source and destination as well as its metadata.
#[derive(Clone, Copy)]
pub(super) enum TaskChange<'a> {
    State {
        expected_from: Option<TaskState>,
        to: TaskState,
    },
    CancelUnclaimedStep(Uuid),
    RetryRepair,
    AcceptRepair,
    ClaimVerifier(&'a str),
    StageVerification(Uuid),
    BlockVerification,
}

/// None means a conditional change did not move the task. In particular, a
/// reviewed retry of an open task only clears its hold and checkout.
pub(super) async fn apply_change_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    change: TaskChange<'_>,
    actor: &str,
    reason: &str,
) -> Result<Option<AppliedTransition>, TransitionError> {
    use TaskChange::*;
    use TaskState::*;
    let current: Option<(String, bool)> = sqlx::query_as(
        "SELECT state, requires_human FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((current, requires_human)) = current else {
        if matches!(change, CancelUnclaimedStep(_)) {
            return Ok(None);
        }
        return Err(TransitionError::Refused(TransitionRefusal::NotFound));
    };
    let from = TaskState::parse(&current)
        .ok_or_else(|| TransitionError::Refused(TransitionRefusal::UnknownState(current)))?;
    let (expected_from, to) = match change {
        State { expected_from, to } => (expected_from, to),
        CancelUnclaimedStep(_) if matches!(from, Open | Blocked | WaitingAdmin) => {
            (None, Cancelled)
        }
        RetryRepair if from == Open => {
            sqlx::query(
                "UPDATE tasks SET requires_human=false, checked_out_by=NULL, checked_out_until=NULL, updated_at=now() WHERE id=$1 AND company_id=$2",
            )
            .bind(task_id)
            .bind(company_id)
            .execute(&mut **tx)
            .await?;
            return Ok(None);
        }
        RetryRepair if matches!(from, Blocked | InProgress) => (None, Open),
        AcceptRepair if from == Blocked && requires_human => (Some(Blocked), Open),
        CancelUnclaimedStep(_) | RetryRepair | AcceptRepair => return Ok(None),
        // Checkout admission can also admit a renewal, which already holds the lease.
        ClaimVerifier(_) if from == InProgress => return Ok(None),
        ClaimVerifier(_) => (Some(Open), InProgress),
        StageVerification(_) => (Some(InProgress), ClosePending),
        BlockVerification => (Some(InProgress), Blocked),
    };
    if let Some(expected) = expected_from {
        if expected != from {
            return Err(TransitionError::Refused(TransitionRefusal::Unexpected {
                expected,
                actual: from,
            }));
        }
    }
    if !from.can_transition_to(to) {
        return Err(TransitionError::Refused(TransitionRefusal::NotAllowed {
            from,
            to,
        }));
    }
    // The event-sourcing trigger reads these transaction-local settings for
    // actor/reason attribution when present; the columns are what it copies.
    sqlx::query(
        "SELECT set_config('hsm.task_event_actor',$1,true), \
                set_config('hsm.task_event_reason',$2,true)",
    )
    .bind(actor)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    let mut update = sqlx::QueryBuilder::<Postgres>::new("UPDATE tasks SET state=");
    update.push_bind(to.as_str()).push(", updated_at=now()");
    match change {
        State { .. } => {}
        CancelUnclaimedStep(instance_id) => {
            update
                .push(", checked_out_by=NULL, checked_out_until=NULL, status_reason=")
                .push_bind(format!("process_instance_cancelled:{instance_id}"));
        }
        AcceptRepair => {
            update.push(", requires_human=false");
        }
        ClaimVerifier(agent) => {
            update
                .push(", checked_out_by=")
                .push_bind(agent)
                .push(", checked_out_until=now()+interval '2 minutes'");
        }
        RetryRepair | StageVerification(_) | BlockVerification => {
            update
                .push(", checked_out_by=NULL, checked_out_until=NULL, requires_human=")
                .push_bind(matches!(change, BlockVerification));
            if let StageVerification(run) = change {
                // PostgreSQL validates the exact settlement-pending run on this UPDATE.
                update.push(", terminal_run_id=").push_bind(run);
            }
        }
    }
    update
        .push(" WHERE id=")
        .push_bind(task_id)
        .push(" AND company_id=")
        .push_bind(company_id)
        .push(" AND state=")
        .push_bind(from.as_str())
        .push(" RETURNING id");
    let written = update
        .build_query_scalar::<Uuid>()
        .fetch_optional(&mut **tx)
        .await?;
    if written != Some(task_id) {
        // The row was locked, so this can only be a concurrent DELETE.
        return Err(TransitionError::Refused(TransitionRefusal::NotFound));
    }
    Ok(Some(AppliedTransition { from, to }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_str_round_trips_through_parse() {
        for state in TaskState::ALL {
            assert_eq!(TaskState::parse(state.as_str()), Some(state));
        }
        assert_eq!(TaskState::parse("Open"), None);
        assert_eq!(TaskState::parse(" open"), None);
        assert_eq!(TaskState::parse("todo"), None);
    }

    /// The vocabulary is what migration 20260901040000 enforces. Editing one
    /// without the other is the bug this test catches.
    #[test]
    fn vocabulary_matches_the_database_check_constraint() {
        let migration =
            include_str!("../../migrations/20260901040000__tasks_state_vocabulary_check.sql");
        for state in TaskState::ALL {
            let literal = format!("'{}'", state.as_str());
            assert!(
                migration.contains(&literal),
                "{literal} is in the Rust vocabulary but not the CHECK constraint"
            );
        }
        let constraint = migration
            .split("ADD CONSTRAINT tasks_state_chk")
            .nth(1)
            .expect("constraint block");
        let literals = constraint.matches('\'').count() / 2;
        assert_eq!(
            literals,
            TaskState::ALL.len(),
            "the CHECK constraint names a state the Rust vocabulary does not"
        );
    }

    #[test]
    fn terminality_table() {
        assert!(TaskState::Done.is_terminal());
        assert!(TaskState::Closed.is_terminal());
        assert!(TaskState::Cancelled.is_terminal());
        assert!(
            !TaskState::ClosePending.is_terminal(),
            "an external close is still owed; the task is live"
        );
        for state in [
            TaskState::Open,
            TaskState::InProgress,
            TaskState::Blocked,
            TaskState::WaitingAdmin,
        ] {
            assert!(!state.is_terminal(), "{state} is live");
        }
    }

    #[test]
    fn only_open_is_dispatchable() {
        for state in TaskState::ALL {
            assert_eq!(state.is_dispatchable(), state == TaskState::Open, "{state}");
        }
    }

    #[test]
    fn no_state_transitions_to_itself() {
        for state in TaskState::ALL {
            assert!(!state.can_transition_to(state), "{state} -> {state}");
        }
    }

    #[test]
    fn cancelled_has_no_exit() {
        for to in TaskState::ALL {
            assert!(
                !TaskState::Cancelled.can_transition_to(to),
                "cancelled -> {to}"
            );
        }
    }

    /// The worker lane's writes, as they exist today, must all be legal.
    #[test]
    fn worker_lane_transitions_are_allowed() {
        use TaskState::*;
        for (from, to) in [
            (Open, InProgress),
            (InProgress, Done),
            (InProgress, ClosePending),
            (ClosePending, Done),
            (ClosePending, Closed),
            (InProgress, Open),
            (InProgress, WaitingAdmin),
            (WaitingAdmin, Open),
            (Blocked, Open),
        ] {
            assert!(from.can_transition_to(to), "{from} -> {to}");
        }
    }

    #[test]
    fn finishing_requires_having_been_in_progress() {
        use TaskState::*;
        for from in [Open, Blocked, WaitingAdmin] {
            assert!(!from.can_transition_to(Done), "{from} -> done");
            assert!(
                !from.can_transition_to(ClosePending),
                "{from} -> close_pending"
            );
            assert!(!from.can_transition_to(Closed), "{from} -> closed");
        }
    }

    #[test]
    fn terminal_exits_are_only_the_governed_reopen() {
        use TaskState::*;
        for from in [Done, Closed] {
            for to in TaskState::ALL {
                let allowed = from.can_transition_to(to);
                let expected = to == Open || (from == Done && to == Closed);
                assert_eq!(allowed, expected, "{from} -> {to}");
            }
        }
    }

    #[test]
    fn refusals_name_both_ends() {
        let refusal = TransitionRefusal::NotAllowed {
            from: TaskState::Open,
            to: TaskState::Done,
        };
        assert_eq!(
            refusal.to_string(),
            "task transition open -> done is not allowed"
        );
    }
}
