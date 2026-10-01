//! Proactive trigger checks: the decision core that lets a scheduled or polled
//! trigger subscription decide "nothing to do" without escalating.
//!
//! Design: `docs/plans/2026-09-30-proactive-check-and-quiet-outcome.md`.
//! Bead: `hsm-proactive-quiet-check-yqo7`.
//!
//! # What this module is and is not
//!
//! This is the pure layer: parse the optional `filter_spec.check` block, and
//! given one probe result plus the previous check state, decide whether the
//! occurrence is quiet, notifies an operator, or escalates through the
//! subscription's existing action. It performs no I/O and runs no probe.
//!
//! The probes (a fixed allow-list of read-only ledger counts) and the state
//! writes live in the root crate's `company_os::trigger_check`. Keeping them
//! apart mirrors `wait_condition` / `wait_poller`: every rule here is tested
//! without a database.
//!
//! # Rules that keep a check from hiding work
//!
//! * A probe that fails escalates. A broken check must surface as a task, not
//!   as silence. With `on_change_only`, the same error text escalates once;
//!   a different error escalates again.
//! * There is no arbitrary SQL and no model call. An LLM-evaluated check is a
//!   worker run, which the existing escalation path already provides.
//! * `on_change_only` (default `true`) suppresses a repeat escalation for the
//!   exact same matching set, so a standing condition alerts once, not every
//!   tick. Dropping below the threshold clears the remembered set, so a later
//!   recurrence alerts again.

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const TRIGGER_CHECK_SCHEMA_V1: &str = "hsm.company_os.trigger_check.v1";

/// Upper bound for every `older_than_hours` argument (one year).
pub const MAX_OLDER_THAN_HOURS: u32 = 8_760;
/// Upper bound on `tasks_in_state.states`.
pub const MAX_TASK_STATES: usize = 16;
const MAX_STATE_LEN: usize = 32;

/// One named, read-only ledger count. The root crate owns the SQL for each
/// variant; callers can only pick from this list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerQuery {
    /// Open tasks (not `done` / `cancelled`) whose `due_at` is more than
    /// `older_than_hours` in the past.
    TasksOverdue { older_than_hours: u32 },
    /// Tasks currently in one of `states`.
    TasksInState { states: Vec<String> },
    /// Approval requests still `pending` after `older_than_hours`.
    ApprovalsPending { older_than_hours: u32 },
    /// Trigger delivery errors logged since the previous check.
    TriggerErrors,
    /// Memory entries created since the previous check.
    MemoryEntriesSince,
}

impl LedgerQuery {
    pub fn name(&self) -> &'static str {
        match self {
            Self::TasksOverdue { .. } => "tasks_overdue",
            Self::TasksInState { .. } => "tasks_in_state",
            Self::ApprovalsPending { .. } => "approvals_pending",
            Self::TriggerErrors => "trigger_errors",
            Self::MemoryEntriesSince => "memory_entries_since",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Ne,
}

impl CompareOp {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "gt" => Self::Gt,
            "gte" => Self::Gte,
            "lt" => Self::Lt,
            "lte" => Self::Lte,
            "eq" => Self::Eq,
            "ne" => Self::Ne,
            _ => return None,
        })
    }

    pub fn holds(self, left: i64, right: i64) -> bool {
        match self {
            Self::Gt => left > right,
            Self::Gte => left >= right,
            Self::Lt => left < right,
            Self::Lte => left <= right,
            Self::Eq => left == right,
            Self::Ne => left != right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EscalateWhen {
    pub op: CompareOp,
    pub value: i64,
}

/// Where a `Notify` outcome goes: a registered operator notice target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotifySpec {
    pub target_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerCheckSpec {
    pub query: LedgerQuery,
    pub escalate_when: EscalateWhen,
    pub on_change_only: bool,
    pub notify: Option<NotifySpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerCheckError {
    pub field: &'static str,
    pub reason: String,
}

impl std::fmt::Display for TriggerCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid trigger check `{}`: {}", self.field, self.reason)
    }
}

impl std::error::Error for TriggerCheckError {}

fn invalid(field: &'static str, reason: impl Into<String>) -> TriggerCheckError {
    TriggerCheckError {
        field,
        reason: reason.into(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    schema: String,
    probe: RawProbe,
    escalate_when: RawEscalateWhen,
    #[serde(default)]
    on_change_only: Option<bool>,
    #[serde(default)]
    notify: Option<RawNotify>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProbe {
    kind: String,
    query: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEscalateWhen {
    op: String,
    value: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNotify {
    target_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoursArgs {
    older_than_hours: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatesArgs {
    states: Vec<String>,
}

fn parse_hours(args: Option<&Value>) -> Result<u32, TriggerCheckError> {
    let args = args.ok_or_else(|| invalid("probe.args", "older_than_hours is required"))?;
    let parsed: HoursArgs = serde_json::from_value(args.clone())
        .map_err(|e| invalid("probe.args", e.to_string()))?;
    if parsed.older_than_hours > MAX_OLDER_THAN_HOURS {
        return Err(invalid(
            "probe.args.older_than_hours",
            format!("must be at most {MAX_OLDER_THAN_HOURS}"),
        ));
    }
    Ok(parsed.older_than_hours)
}

fn require_no_args(args: Option<&Value>) -> Result<(), TriggerCheckError> {
    match args {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(map)) if map.is_empty() => Ok(()),
        Some(_) => Err(invalid("probe.args", "this query takes no arguments")),
    }
}

fn parse_states(args: Option<&Value>) -> Result<Vec<String>, TriggerCheckError> {
    let args = args.ok_or_else(|| invalid("probe.args", "states is required"))?;
    let parsed: StatesArgs = serde_json::from_value(args.clone())
        .map_err(|e| invalid("probe.args", e.to_string()))?;
    let mut states: Vec<String> = parsed
        .states
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    states.sort();
    states.dedup();
    if states.is_empty() {
        // Empty reads as vacuously true or false; neither is a safe gate.
        return Err(invalid("probe.args.states", "must not be empty"));
    }
    if states.len() > MAX_TASK_STATES {
        return Err(invalid(
            "probe.args.states",
            format!("at most {MAX_TASK_STATES} states"),
        ));
    }
    if let Some(bad) = states.iter().find(|s| {
        s.is_empty()
            || s.len() > MAX_STATE_LEN
            || !s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    }) {
        return Err(invalid(
            "probe.args.states",
            format!("`{bad}` is not a task state name"),
        ));
    }
    Ok(states)
}

impl TriggerCheckSpec {
    /// Read the optional `check` block from a subscription's `filter_spec`.
    /// `Ok(None)` means the subscription has no check and keeps its existing
    /// behaviour.
    pub fn from_filter_spec(filter_spec: &Value) -> Result<Option<Self>, TriggerCheckError> {
        match filter_spec.get("check") {
            None | Some(Value::Null) => Ok(None),
            Some(check) => Self::parse(check).map(Some),
        }
    }

    pub fn parse(check: &Value) -> Result<Self, TriggerCheckError> {
        let raw: RawCheck =
            serde_json::from_value(check.clone()).map_err(|e| invalid("check", e.to_string()))?;
        if raw.schema != TRIGGER_CHECK_SCHEMA_V1 {
            return Err(invalid(
                "check.schema",
                format!("expected {TRIGGER_CHECK_SCHEMA_V1}"),
            ));
        }
        if raw.probe.kind != "ledger_count" {
            return Err(invalid("probe.kind", "only `ledger_count` is supported"));
        }
        let args = raw.probe.args.as_ref();
        let query = match raw.probe.query.as_str() {
            "tasks_overdue" => LedgerQuery::TasksOverdue {
                older_than_hours: parse_hours(args)?,
            },
            "tasks_in_state" => LedgerQuery::TasksInState {
                states: parse_states(args)?,
            },
            "approvals_pending" => LedgerQuery::ApprovalsPending {
                older_than_hours: parse_hours(args)?,
            },
            "trigger_errors" => {
                require_no_args(args)?;
                LedgerQuery::TriggerErrors
            }
            "memory_entries_since" => {
                require_no_args(args)?;
                LedgerQuery::MemoryEntriesSince
            }
            other => {
                return Err(invalid(
                    "probe.query",
                    format!("unknown ledger query `{other}`"),
                ))
            }
        };
        let op = CompareOp::parse(&raw.escalate_when.op).ok_or_else(|| {
            invalid(
                "escalate_when.op",
                "expected one of gt, gte, lt, lte, eq, ne",
            )
        })?;
        Ok(Self {
            query,
            escalate_when: EscalateWhen {
                op,
                value: raw.escalate_when.value,
            },
            on_change_only: raw.on_change_only.unwrap_or(true),
            notify: raw.notify.map(|n| NotifySpec {
                target_id: n.target_id,
            }),
        })
    }
}

/// What one probe observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResult {
    pub count: i64,
    /// Stable identity of the matching set (see [`fingerprint_ids`]).
    pub fingerprint: String,
}

/// Hash of the sorted, de-duplicated ids that matched a probe. Order of the
/// input does not matter.
pub fn fingerprint_ids<I, S>(ids: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut ids: Vec<String> = ids.into_iter().map(|s| s.as_ref().to_string()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.trigger-check.fingerprint.v1");
    for id in &ids {
        hasher.update([0u8]);
        hasher.update(id.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomeKind {
    Quiet,
    Notify,
    Escalate,
}

impl OutcomeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::Notify => "notify",
            Self::Escalate => "escalate",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "quiet" => Self::Quiet,
            "notify" => Self::Notify,
            "escalate" => Self::Escalate,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuietReason {
    /// The escalation condition does not hold.
    BelowThreshold,
    /// The condition holds, but for the exact set already reported.
    Unchanged,
    /// The probe failed with the error already escalated.
    SameProbeError,
}

impl QuietReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BelowThreshold => "below_threshold",
            Self::Unchanged => "unchanged",
            Self::SameProbeError => "same_probe_error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Quiet(QuietReason),
    Notify,
    Escalate,
}

impl CheckOutcome {
    pub fn kind(self) -> OutcomeKind {
        match self {
            Self::Quiet(_) => OutcomeKind::Quiet,
            Self::Notify => OutcomeKind::Notify,
            Self::Escalate => OutcomeKind::Escalate,
        }
    }
}

/// Persisted per-subscription state between checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckState {
    pub last_outcome: Option<OutcomeKind>,
    /// Fingerprint of the set last reported (notified or escalated). Cleared
    /// when the condition stops holding.
    pub reported_fingerprint: Option<String>,
    pub last_count: Option<i64>,
    /// Error text of the last failed probe; cleared by a successful probe.
    pub last_probe_error: Option<String>,
    pub quiet_streak: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckDecision {
    pub outcome: CheckOutcome,
    /// Set when the probe failed; the outcome is then `Escalate`, or
    /// `Quiet(SameProbeError)` for an already escalated repeat.
    pub probe_error: Option<String>,
    pub next_state: CheckState,
    /// The outcome kind differs from the previous one. Callers write one
    /// delivery-log row per transition into quiet, never one per quiet tick.
    pub transition: bool,
}

/// Decide one check. `probe` is the probe's result, or its error text.
pub fn decide(
    spec: &TriggerCheckSpec,
    probe: Result<&ProbeResult, &str>,
    previous: &CheckState,
) -> CheckDecision {
    let (outcome, probe_error, reported_fingerprint, last_count) = match probe {
        Err(error) => {
            let repeat = spec.on_change_only
                && previous.last_probe_error.as_deref() == Some(error)
                && previous.last_outcome.is_some();
            let outcome = if repeat {
                CheckOutcome::Quiet(QuietReason::SameProbeError)
            } else {
                CheckOutcome::Escalate
            };
            (
                outcome,
                Some(error.to_string()),
                previous.reported_fingerprint.clone(),
                previous.last_count,
            )
        }
        Ok(result) => {
            let holds = spec
                .escalate_when
                .op
                .holds(result.count, spec.escalate_when.value);
            if !holds {
                (
                    CheckOutcome::Quiet(QuietReason::BelowThreshold),
                    None,
                    None,
                    Some(result.count),
                )
            } else if spec.on_change_only
                && previous.reported_fingerprint.as_deref() == Some(result.fingerprint.as_str())
            {
                (
                    CheckOutcome::Quiet(QuietReason::Unchanged),
                    None,
                    previous.reported_fingerprint.clone(),
                    Some(result.count),
                )
            } else {
                let outcome = if spec.notify.is_some() {
                    CheckOutcome::Notify
                } else {
                    CheckOutcome::Escalate
                };
                (
                    outcome,
                    None,
                    Some(result.fingerprint.clone()),
                    Some(result.count),
                )
            }
        }
    };
    let kind = outcome.kind();
    let quiet_streak = match (kind, previous.last_outcome) {
        (OutcomeKind::Quiet, Some(OutcomeKind::Quiet)) => previous.quiet_streak.saturating_add(1),
        (OutcomeKind::Quiet, _) => 1,
        _ => 0,
    };
    CheckDecision {
        outcome,
        next_state: CheckState {
            last_outcome: Some(kind),
            reported_fingerprint,
            last_count,
            last_probe_error: probe_error.clone(),
            quiet_streak,
        },
        probe_error,
        transition: previous.last_outcome != Some(kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_json(query: &str, args: Value) -> Value {
        json!({
            "check": {
                "schema": TRIGGER_CHECK_SCHEMA_V1,
                "probe": { "kind": "ledger_count", "query": query, "args": args },
                "escalate_when": { "op": "gt", "value": 0 }
            }
        })
    }

    fn overdue_spec() -> TriggerCheckSpec {
        TriggerCheckSpec::from_filter_spec(&spec_json(
            "tasks_overdue",
            json!({ "older_than_hours": 24 }),
        ))
        .unwrap()
        .unwrap()
    }

    fn probe(count: i64, ids: &[&str]) -> ProbeResult {
        ProbeResult {
            count,
            fingerprint: fingerprint_ids(ids.iter().copied()),
        }
    }

    #[test]
    fn absent_check_keeps_existing_behaviour() {
        assert_eq!(
            TriggerCheckSpec::from_filter_spec(&json!({ "interval_sec": 300 })).unwrap(),
            None
        );
        assert_eq!(
            TriggerCheckSpec::from_filter_spec(&json!({ "check": null })).unwrap(),
            None
        );
    }

    #[test]
    fn parses_every_allow_listed_query() {
        let cases = [
            ("tasks_overdue", json!({ "older_than_hours": 0 })),
            ("tasks_in_state", json!({ "states": ["blocked", "Waiting_Admin"] })),
            ("approvals_pending", json!({ "older_than_hours": 48 })),
            ("trigger_errors", Value::Null),
            ("memory_entries_since", json!({})),
        ];
        for (query, args) in cases {
            let spec = TriggerCheckSpec::from_filter_spec(&spec_json(query, args))
                .unwrap_or_else(|e| panic!("{query}: {e}"))
                .unwrap();
            assert_eq!(spec.query.name(), query);
            assert!(spec.on_change_only, "on_change_only defaults to true");
        }
        let spec = TriggerCheckSpec::from_filter_spec(&spec_json(
            "tasks_in_state",
            json!({ "states": ["waiting_admin", "blocked", "blocked"] }),
        ))
        .unwrap()
        .unwrap();
        assert_eq!(
            spec.query,
            LedgerQuery::TasksInState {
                states: vec!["blocked".into(), "waiting_admin".into()]
            }
        );
    }

    #[test]
    fn rejects_anything_outside_the_allow_list() {
        let bad = [
            spec_json("raw_sql", json!({ "sql": "select 1" })),
            spec_json("tasks_overdue", Value::Null),
            spec_json("tasks_overdue", json!({ "older_than_hours": 8761 })),
            spec_json("tasks_overdue", json!({ "older_than_hours": 1, "extra": 1 })),
            spec_json("tasks_in_state", json!({ "states": [] })),
            spec_json("tasks_in_state", json!({ "states": ["done; drop table"] })),
            spec_json("trigger_errors", json!({ "since": "x" })),
            json!({ "check": { "schema": "v0", "probe": { "kind": "ledger_count", "query": "trigger_errors" }, "escalate_when": { "op": "gt", "value": 0 } } }),
            json!({ "check": { "schema": TRIGGER_CHECK_SCHEMA_V1, "probe": { "kind": "http_probe", "query": "trigger_errors" }, "escalate_when": { "op": "gt", "value": 0 } } }),
            json!({ "check": { "schema": TRIGGER_CHECK_SCHEMA_V1, "probe": { "kind": "ledger_count", "query": "trigger_errors" }, "escalate_when": { "op": "approx", "value": 0 } } }),
            json!({ "check": { "schema": TRIGGER_CHECK_SCHEMA_V1, "probe": { "kind": "ledger_count", "query": "trigger_errors" }, "escalate_when": { "op": "gt", "value": 0 }, "typo": true } }),
        ];
        for filter_spec in bad {
            assert!(
                TriggerCheckSpec::from_filter_spec(&filter_spec).is_err(),
                "accepted invalid check: {filter_spec}"
            );
        }
    }

    #[test]
    fn fingerprint_ignores_order_and_duplicates() {
        assert_eq!(fingerprint_ids(["b", "a", "a"]), fingerprint_ids(["a", "b"]));
        assert_ne!(fingerprint_ids(["a", "b"]), fingerprint_ids(["a", "c"]));
        assert_ne!(
            fingerprint_ids(["ab"]),
            fingerprint_ids(["a", "b"]),
            "separator must keep ids distinct"
        );
        assert_ne!(fingerprint_ids(Vec::<String>::new()), fingerprint_ids([""]));
    }

    #[test]
    fn compare_ops_hold_as_named() {
        use CompareOp::*;
        let expected = [
            (Gt, [false, false, true]),
            (Gte, [false, true, true]),
            (Lt, [true, false, false]),
            (Lte, [true, true, false]),
            (Eq, [false, true, false]),
            (Ne, [true, false, true]),
        ];
        for (op, results) in expected {
            for (left, want) in [0, 1, 2].into_iter().zip(results) {
                assert_eq!(op.holds(left, 1), want, "{op:?} {left} vs 1");
            }
        }
    }

    #[test]
    fn below_threshold_is_quiet_and_clears_reported_set() {
        let previous = CheckState {
            last_outcome: Some(OutcomeKind::Escalate),
            reported_fingerprint: Some("sha256:old".into()),
            last_count: Some(3),
            last_probe_error: None,
            quiet_streak: 0,
        };
        let decision = decide(&overdue_spec(), Ok(&probe(0, &[])), &previous);
        assert_eq!(decision.outcome, CheckOutcome::Quiet(QuietReason::BelowThreshold));
        assert_eq!(decision.next_state.reported_fingerprint, None);
        assert_eq!(decision.next_state.quiet_streak, 1);
        assert!(decision.transition);
    }

    #[test]
    fn same_set_escalates_once_then_stays_quiet() {
        let spec = overdue_spec();
        let result = probe(2, &["t1", "t2"]);
        let first = decide(&spec, Ok(&result), &CheckState::default());
        assert_eq!(first.outcome, CheckOutcome::Escalate);
        assert!(first.transition);

        let second = decide(&spec, Ok(&result), &first.next_state);
        assert_eq!(second.outcome, CheckOutcome::Quiet(QuietReason::Unchanged));
        assert!(second.transition);

        let third = decide(&spec, Ok(&result), &second.next_state);
        assert_eq!(third.outcome, CheckOutcome::Quiet(QuietReason::Unchanged));
        assert!(!third.transition, "a quiet streak must not log every tick");
        assert_eq!(third.next_state.quiet_streak, 2);

        let changed = decide(&spec, Ok(&probe(3, &["t1", "t2", "t3"])), &third.next_state);
        assert_eq!(changed.outcome, CheckOutcome::Escalate);
        assert_eq!(changed.next_state.quiet_streak, 0);
    }

    #[test]
    fn recurrence_after_clearing_reports_again() {
        let spec = overdue_spec();
        let result = probe(1, &["t1"]);
        let first = decide(&spec, Ok(&result), &CheckState::default());
        let cleared = decide(&spec, Ok(&probe(0, &[])), &first.next_state);
        let again = decide(&spec, Ok(&result), &cleared.next_state);
        assert_eq!(again.outcome, CheckOutcome::Escalate);
    }

    #[test]
    fn on_change_only_false_escalates_every_time() {
        let mut spec = overdue_spec();
        spec.on_change_only = false;
        let result = probe(1, &["t1"]);
        let first = decide(&spec, Ok(&result), &CheckState::default());
        let second = decide(&spec, Ok(&result), &first.next_state);
        assert_eq!(second.outcome, CheckOutcome::Escalate);
        assert!(!second.transition);
    }

    #[test]
    fn notify_target_turns_escalation_into_notify() {
        let mut spec = overdue_spec();
        spec.notify = Some(NotifySpec {
            target_id: Uuid::nil(),
        });
        let decision = decide(&spec, Ok(&probe(1, &["t1"])), &CheckState::default());
        assert_eq!(decision.outcome, CheckOutcome::Notify);
        assert_eq!(decision.next_state.last_outcome, Some(OutcomeKind::Notify));
    }

    #[test]
    fn probe_error_always_escalates_and_keeps_reported_set() {
        let mut spec = overdue_spec();
        spec.notify = Some(NotifySpec {
            target_id: Uuid::nil(),
        });
        let previous = CheckState {
            last_outcome: Some(OutcomeKind::Quiet),
            reported_fingerprint: Some("sha256:kept".into()),
            last_count: Some(4),
            last_probe_error: None,
            quiet_streak: 9,
        };
        let decision = decide(&spec, Err("relation does not exist"), &previous);
        assert_eq!(decision.outcome, CheckOutcome::Escalate);
        assert_eq!(decision.probe_error.as_deref(), Some("relation does not exist"));
        assert_eq!(
            decision.next_state.reported_fingerprint.as_deref(),
            Some("sha256:kept")
        );
        assert_eq!(decision.next_state.last_count, Some(4));
        assert_eq!(decision.next_state.quiet_streak, 0);
        assert!(decision.transition);
    }

    #[test]
    fn repeated_probe_error_escalates_once() {
        let spec = overdue_spec();
        let first = decide(&spec, Err("timeout"), &CheckState::default());
        assert_eq!(first.outcome, CheckOutcome::Escalate);
        let repeat = decide(&spec, Err("timeout"), &first.next_state);
        assert_eq!(repeat.outcome, CheckOutcome::Quiet(QuietReason::SameProbeError));
        let different = decide(&spec, Err("permission denied"), &repeat.next_state);
        assert_eq!(different.outcome, CheckOutcome::Escalate);
        let recovered = decide(&spec, Ok(&probe(0, &[])), &different.next_state);
        assert_eq!(recovered.next_state.last_probe_error, None);
        let again = decide(&spec, Err("timeout"), &recovered.next_state);
        assert_eq!(again.outcome, CheckOutcome::Escalate, "a recovery re-arms the error");

        let mut always = overdue_spec();
        always.on_change_only = false;
        let first = decide(&always, Err("timeout"), &CheckState::default());
        let repeat = decide(&always, Err("timeout"), &first.next_state);
        assert_eq!(repeat.outcome, CheckOutcome::Escalate);
    }

    #[test]
    fn outcome_kind_round_trips() {
        for kind in [OutcomeKind::Quiet, OutcomeKind::Notify, OutcomeKind::Escalate] {
            assert_eq!(OutcomeKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(OutcomeKind::parse("success"), None);
    }
}
