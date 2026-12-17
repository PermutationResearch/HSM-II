//! Mechanical `worker_lite` vs `worker_full` envelopes (budget, tools, audit).
//!
//! # Operator vocabulary
//!
//! These two lanes are the dispatch contract an operator actually chooses
//! between, so they carry operator-facing names alongside their wire names:
//!
//! | wire name (persisted) | operator label | what it means |
//! |---|---|---|
//! | `worker_lite`  | **scout** | investigates and reports; cannot mutate |
//! | `worker_full`  | **ship**  | may mutate through governed re-entry |
//!
//! The labels are vocabulary, not a second mechanism. Enforcement was already
//! here and is unchanged: [`lite_lane_tool_allowed`] blocks the mutating tool
//! names, and the worker runtime independently filters the granted capability
//! set by the same predicate, so a scout is refused twice over. `as_str` stays
//! the persisted form so existing rows, receipts, and kill switches keep
//! matching.

use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerLane {
    Lite,
    Full,
}

impl WorkerLane {
    /// Resolve an operator-supplied lane name.
    ///
    /// Absent means [`WorkerLane::Full`], which is the long-standing default
    /// for callers that never specified a lane.
    ///
    /// An **unrecognized** name is refused rather than defaulted. That
    /// distinction is the whole point of this returning a `Result`: the
    /// previous lenient form mapped every unknown string to `Full`, so
    /// `"scout"`, `"read-only"`, or a plain typo requested the most
    /// restricted lane and silently received the most permissive one. A
    /// mis-spelled restriction must fail closed — refusing costs the operator
    /// one retry, whereas defaulting hands a run mutation authority nobody
    /// asked it to have.
    ///
    /// # Errors
    ///
    /// Names the unrecognized value and lists the accepted forms.
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let Some(name) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Full);
        };
        match name.to_lowercase().as_str() {
            "worker_lite" | "lite" | "inspect" | "scout" => Ok(Self::Lite),
            "worker_full" | "full" | "execute" | "ship" => Ok(Self::Full),
            other => Err(format!(
                "unknown worker lane {other:?}; expected scout (worker_lite, lite, inspect) \
                 or ship (worker_full, full, execute)"
            )),
        }
    }

    /// Persisted / wire form. Stable: receipts, kill switches, and stored rows
    /// match on these strings.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lite => "worker_lite",
            Self::Full => "worker_full",
        }
    }

    /// Operator-facing name for consoles, briefs, and dispatch confirmations.
    ///
    /// Deliberately not the persisted form — renaming what an operator reads
    /// should never require a data migration.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lite => "scout",
            Self::Full => "ship",
        }
    }

    /// Whether this lane may change anything.
    ///
    /// The single question the two labels exist to answer, exposed so a
    /// surface can render the consequence rather than restate the name.
    pub fn can_mutate(self) -> bool {
        matches!(self, Self::Full)
    }
}

pub fn rlm_max_steps(lane: WorkerLane) -> usize {
    let env_key = match lane {
        WorkerLane::Lite => "HSM_WORKER_LITE_RLM_MAX_STEPS",
        WorkerLane::Full => "HSM_WORKER_FULL_RLM_MAX_STEPS",
    };
    let default = match lane {
        WorkerLane::Lite => 6,
        WorkerLane::Full => 12,
    };
    std::env::var(env_key)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0 && *n <= 30)
        .unwrap_or(default)
}

/// Tool-loop turns a lane allows: the lane default, or a requested count
/// clamped to the lane ceiling (Lite 4, Full 12).
///
/// Full defaults to 10, the turn count the native loop ran before lanes
/// governed it, so enforcing lanes changes only Lite runs.
pub fn hermes_max_turns(lane: WorkerLane, requested_turns: Option<u8>) -> u8 {
    if let Some(t) = requested_turns.filter(|n| *n > 0) {
        return match lane {
            WorkerLane::Lite => t.min(4),
            WorkerLane::Full => t.min(12),
        };
    }
    match lane {
        WorkerLane::Lite => 4,
        WorkerLane::Full => 10,
    }
}

/// Turn cap the native tool loop enforces for a worker run in `lane`.
///
/// `HSM_HERMES_MAX_TURNS` (passed as `env_turns`) is an operator setting: it
/// may lower the cap, or raise it up to the lane ceiling, never past it. An
/// unparsable or zero value is ignored.
pub fn native_loop_max_turns(lane: WorkerLane, env_turns: Option<&str>) -> usize {
    let requested = env_turns.and_then(|raw| raw.trim().parse::<u8>().ok());
    usize::from(hermes_max_turns(lane, requested))
}

pub fn worker_lane_policy_markdown(lane: WorkerLane) -> String {
    match lane {
        WorkerLane::Lite => "## Worker lane: inspect (worker_lite)\n\n\
            - **Read-only**: list/search/read/grep/company_* queries that do not mutate state.\n\
            - **Forbidden**: bash, file writes/edits, task creation/update, promotions, credentials, \
              checkout, spawn, or any destructive/edit tool.\n\
            - **Budget**: fewer REPL steps; answer with evidence citations; stop when inspect goal is met.\n\
            - If mutation is required, state that the operator must re-issue as an **execute** turn.\n\n"
            .to_string(),
        WorkerLane::Full => "## Worker lane: execute (worker_full)\n\n\
            - Mutating file/task tools are allowed when justified by task evidence. Bash is usable only when the selected runtime explicitly exposes it; the RLM bridge does not.\n\
            - Prefer `company_task_requires_human` before high-risk writes.\n\
            - Full step budget and audit trail apply.\n\n"
            .to_string(),
    }
}

/// Block obvious mutating tool names in lite lane (executor / REPL guardrail).
pub fn lite_lane_tool_allowed(tool_name: &str) -> bool {
    let t = tool_name.trim().to_lowercase();
    if t.is_empty() {
        return true;
    }
    const BLOCKED: &[&str] = &[
        "bash",
        "write",
        "edit",
        "patch",
        "company_create_task",
        // A scout-lane child must not spawn further children; the mutating
        // spawn tool is worker-lane only (the server also refuses by depth
        // and tree budget, but the lane blocks it at the tool boundary).
        "company_delegate_subagent",
        "company_update_task",
        "company_task_requires_human",
        "company_papercut",
        "company_checkout_task",
        "company_spawn",
        "company_promote",
        "company_credentials",
        "company_delete",
    ];
    !BLOCKED.iter().any(|b| t == *b || t.contains(b))
}

pub fn lane_audit_json(lane: WorkerLane) -> serde_json::Value {
    json!({
        "worker_lane": lane.as_str(),
        "lane_label": lane.label(),
        "rlm_max_steps": rlm_max_steps(lane),
        "hermes_max_turns": hermes_max_turns(lane, None),
        "mutating_tools": lane.can_mutate(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The regression this signature change exists to prevent. Every one of
    /// these reads as a request to restrict the run; under the previous lenient
    /// parse each returned `Full` and granted mutation authority instead.
    #[test]
    fn an_unrecognized_lane_is_refused_rather_than_escalated_to_full() {
        for attempt in ["scuot", "read-only", "readonly", "inspect-only", "nonsense"] {
            let error = WorkerLane::parse(Some(attempt))
                .expect_err(&format!("{attempt:?} must be refused, not defaulted"));
            assert!(error.contains(attempt), "error should name the bad value");
        }
    }

    #[test]
    fn operator_vocabulary_resolves_to_the_lanes_that_already_enforce_it() {
        for scout in [
            "scout",
            "SCOUT",
            " scout ",
            "worker_lite",
            "lite",
            "inspect",
        ] {
            assert_eq!(WorkerLane::parse(Some(scout)).unwrap(), WorkerLane::Lite);
        }
        for ship in ["ship", "Ship", "worker_full", "full", "execute"] {
            assert_eq!(WorkerLane::parse(Some(ship)).unwrap(), WorkerLane::Full);
        }
    }

    /// Absent and empty keep the historical default; only an unrecognized
    /// *stated* intent is an error.
    #[test]
    fn an_unstated_lane_keeps_the_historical_default() {
        assert_eq!(WorkerLane::parse(None).unwrap(), WorkerLane::Full);
        assert_eq!(WorkerLane::parse(Some("   ")).unwrap(), WorkerLane::Full);
    }

    /// The ambient turn setting tunes a run inside its lane; it never lets a
    /// scout run longer than the lane allows.
    #[test]
    fn the_ambient_turn_setting_cannot_lift_a_lane_past_its_ceiling() {
        assert_eq!(native_loop_max_turns(WorkerLane::Lite, None), 4);
        assert_eq!(native_loop_max_turns(WorkerLane::Lite, Some("10")), 4);
        assert_eq!(native_loop_max_turns(WorkerLane::Lite, Some("2")), 2);
        assert_eq!(native_loop_max_turns(WorkerLane::Full, None), 10);
        assert_eq!(native_loop_max_turns(WorkerLane::Full, Some("4")), 4);
        assert_eq!(native_loop_max_turns(WorkerLane::Full, Some("50")), 12);
        for ignored in ["0", "", "ten", "-3"] {
            assert_eq!(
                native_loop_max_turns(WorkerLane::Lite, Some(ignored)),
                4,
                "{ignored:?} falls back to the lane default"
            );
        }
    }

    /// The label is presentation; `as_str` is data. Swapping them would rename
    /// every persisted lane value.
    #[test]
    fn the_operator_label_is_not_the_persisted_form() {
        assert_eq!(WorkerLane::Lite.as_str(), "worker_lite");
        assert_eq!(WorkerLane::Lite.label(), "scout");
        assert_eq!(WorkerLane::Full.as_str(), "worker_full");
        assert_eq!(WorkerLane::Full.label(), "ship");
    }

    /// A scout must be refused the mutating tool names, not merely labelled.
    /// This pins the label to the enforcement it claims to describe.
    #[test]
    fn the_scout_label_matches_what_the_lane_actually_refuses() {
        assert!(!WorkerLane::Lite.can_mutate());
        assert!(WorkerLane::Full.can_mutate());
        for mutator in [
            "bash",
            "write",
            "edit",
            "patch",
            "company_update_task",
            "company_delegate_subagent",
        ] {
            assert!(
                !lite_lane_tool_allowed(mutator),
                "scout must refuse {mutator}"
            );
        }
        for reader in ["read", "grep", "find", "list_directory"] {
            assert!(lite_lane_tool_allowed(reader), "scout must permit {reader}");
        }
    }
}
