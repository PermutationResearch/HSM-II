# Proactive check and quiet outcome for trigger subscriptions

Status: design, not implemented. Written 2026-09-30 from a static reading of the
code; nothing below has been run.

Comparison artifact that motivated it: Company OS vs Instinct
(https://claude.ai/artifact/PSQmzitHQK7KF8UDkRpwT8).

## Problem

Every scheduled or polled trigger in Company OS ends in an escalation. It
either creates a task or fires a daemon wake that creates a task and a bead. No
stage can look at the company's state, decide there is nothing to do, and stop.

Two consequences follow:

- Proactive checks cost a task, a receipt and possibly a worker run each time
  they fire, even when nothing changed. Operators therefore schedule them
  rarely, and the product stays reactive.
- "Nothing to report" is not a recorded outcome. An operator cannot tell a
  check that ran and found nothing from a check that never ran.

## Current behaviour (evidence)

There are two loops over `company_trigger_subscriptions`
(`migrations/20260428143000__connector_sessions_and_triggers.sql:42`).

1. **Trigger delivery** (`src/company_os/trigger_delivery.rs`). On the
   automation tick, `trigger_subscription_tick` (line 476) loads up to 25
   active `poll`/`schedule` rows. `deliver_subscription` (line 186) checks only
   `status`, `interval_sec` (`interval_due`, line 96) and `action_type`, and
   then inserts a task. The only supported action is `create_task` (line 211).
   - **The `poll` kind does not poll anything.** It creates a task every
     `interval_sec` (default 300s, minimum 30s), whether or not anything
     changed.
2. **Daemon scheduler** (`src/company_os/daemon_scheduler.rs`). Every 60s,
   `daemon_scheduler_tick` (line 151) loads cron rows with action
   `company_daemon_wake`. For each one whose occurrence is due against
   `last_fired_at`, it calls `perform_daemon_wake_tx`
   (`work_package_api.rs:940`), which writes a receipt, a routine run, a task
   and a bead. The watermark commits in the same transaction.

Outcomes are logged to `company_trigger_delivery_log`
(`migrations/20260514120000__session_templates_trigger_log.sql:19`), whose
CHECK constraint only allows `success`, `error` and `skipped`.

A predicate language already exists for parked runs:
`crates/company-os-core/src/wait_condition.rs`, evaluated by
`src/company_os/wait_poller.rs`. Its `http_probe` and `workspace_artifact`
predicates deliberately fail closed (`wait_poller.rs:638`) because no egress
policy owns them. A new check must not quietly gain egress that the wait poller
was refused.

## Design

Add an optional `check` block to `filter_spec`. When it is present, both loops
evaluate it before taking their action. When it is absent, behaviour is
unchanged.

```json
{
  "check": {
    "schema": "hsm.company_os.trigger_check.v1",
    "probe": { "kind": "ledger_count", "query": "tasks_overdue", "args": { "older_than_hours": 24 } },
    "escalate_when": { "op": "gt", "value": 0 },
    "on_change_only": true,
    "notify": null
  }
}
```

### Probes

The first version has one probe kind, `ledger_count`. It selects a named query
from a fixed allow-list in Rust, never arbitrary SQL, and runs it read-only
inside the company's tenant transaction. Starting set:

| query | counts |
|---|---|
| `tasks_overdue` | open tasks whose `tasks.due_at` (indexed by `idx_tasks_company_due_at`) is more than `older_than_hours` in the past |
| `tasks_in_state` | tasks in `args.states`, optionally filtered to a project |
| `approvals_pending` | pending `company_approval_requests` older than N hours |
| `trigger_errors` | `company_trigger_delivery_log` rows with outcome `error` since the last check |
| `memory_entries_since` | new `company_memory_entries` since the last check |

Each query returns a count plus a stable fingerprint: the hash of the sorted
matching ids. The fingerprint is what makes `on_change_only` work.

`http_probe` is out of scope until an egress policy exists. It should share
that owner with the wait poller rather than get its own.

### Decision core

Write the decision core as a pure function in a new module,
`src/company_os/trigger_check.rs`, so it can be tested without a database:

```text
decide(spec, probe_result, previous_state) -> Quiet { reason } | Notify | Escalate
```

- If `escalate_when` is not met, the outcome is `Quiet`.
- If it is met but `on_change_only` is set and the fingerprint equals the
  previous one, the outcome is `Quiet` with reason `unchanged`.
- If it is met and `notify` is configured, the outcome is `Notify`. Otherwise
  it is `Escalate`, which runs the existing action (`create_task` or
  `company_daemon_wake`) unchanged.
- If the probe fails, the outcome is `Escalate`. A broken check must never
  silently hide work. The escalated task carries the probe error.

### State and receipts

A new table, `company_trigger_check_state`, holds one row per subscription:
`subscription_id` (PK), `company_id`, `last_checked_at`, `last_outcome`,
`last_fingerprint`, `last_count`, `quiet_streak`, `updated_at`.

Receipt policy:

- **Quiet:** update the state row only. Write no governance event and no
  delivery-log row for each tick. The memory flood from the dream routing
  snapshot (182k duplicate rows, cleaned up by
  `src/bin/hsm_dream_snapshot_dedupe.rs`) shows what a per-tick write does at
  scale. When an outcome changes (escalate to quiet, or quiet to escalate),
  write one delivery-log row with outcome `quiet` and the streak length that
  ended.
- **Notify and Escalate:** write one receipt, as fires do today. The daemon
  scheduler's rule stays in force: the tick writes nothing, and only an actual
  fire writes.

The migration widens the `company_trigger_delivery_log` outcome CHECK to add
`quiet` and `notified`. Before choosing its version number, inspect the newest
files in `migrations/` (the newest today is `20261001020000`). Another session
may have added one since.

### Watermarks

- **Daemon scheduler:** advance `last_fired_at` for a quiet occurrence too, in
  the same transaction as the state row. A quiet occurrence is a handled
  occurrence, and skipping the advance would re-check the same occurrence every
  tick.
- **Trigger delivery:** a quiet check must not touch `last_delivered_at`.
  `interval_due` gates on that column, so the check instead uses
  `last_checked_at` from the state row as its interval watermark.

### Notify

`Notify` queues one message through the gateway outbound path
(`src/company_os/gateway.rs`, `post_outbound`). It does not add a new delivery
channel. Approval follows the existing rule (`outbound_requires_approval`,
`gateway.rs:33`): email always needs approval, and chat platforms follow their
connector policy.

`notify.target` must name an operator thread the company has registered (bead
3 below). A subscription whose notify target is not registered is rejected when
it is installed, not when it fires.

Notify ships in phase 2. In phase 1, a configured `notify` block is rejected.

## Phases

0. **Evidence first.** Measure how often trigger-created tasks close with no
   change. Join trigger-created tasks to their terminal state over the last 30
   days. If empty wakes are rare, the cost case is weak, and the case rests
   only on the "quiet is now visible" point.
1. **Phase 1.** Pure decision core, the `ledger_count` probes, the state table,
   the migration, and the hook in both loops. Outcomes are quiet and escalate
   only.
2. **Phase 2.** The notify outcome through the gateway, gated on the operator
   thread registry.
3. **Phase 3.** `http_probe`, once an egress policy owner exists. That owner is
   shared with the wait poller.

## Tests

- Unit tests on `decide`:
  - Each `escalate_when` operator.
  - `on_change_only` with the same fingerprint and with a different one.
  - A probe error always escalates.
- sqlx tests on each loop:
  - A quiet check creates no task, run, bead or governance event, and does not
    move `last_delivered_at`.
  - A sequence of quiet, quiet, escalate, quiet writes exactly two delivery-log
    rows.
  - Subscriptions without `check` behave as before. Reuse the existing
    `daemon_scheduler` tests (`tick_fires_due_schedule_subscription_exactly_once`
    and the watermark tests) unchanged.
  - A daemon occurrence that ends quiet advances `last_fired_at` and is not
    re-checked on the next tick.
- Follow the repository rule: remove the hook, watch the quiet tests go red,
  then restore it.

## Out of scope

- Arbitrary SQL or LLM-evaluated checks. An LLM-evaluated check is a worker run,
  and the existing path already provides that.
- Changing auto-dispatch gating.
- External recipients for Notify.
