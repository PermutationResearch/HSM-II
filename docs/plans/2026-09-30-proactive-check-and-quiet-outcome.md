# Proactive check and quiet outcome for trigger subscriptions

Status: phases 0–2 implemented on `feat/proactive-partials` (2026-10-01). Phase 3
(`http_probe`) is open. Beads: `hsm-proactive-quiet-check-yqo7`,
`hsm-operator-notice-targets-n5xe`.

Motivation: the Company OS vs Instinct comparison
(https://claude.ai/artifact/PSQmzitHQK7KF8UDkRpwT8).

## Problem

Before this change, every scheduled or polled trigger escalated. It either
created a task or fired a daemon wake that created a task and a bead. No stage
could look at the company's state, decide there was nothing to do, and stop.
"Nothing to report" was not a recorded outcome either.

## Phase 0: what the local ledger showed (2026-09-30)

A read-only query of the local `hsm_company_os` database found no successful
deliveries from `trigger_subscription_tick`, ever. It found 147,632 `skipped`
rows (72 MB) in `company_trigger_delivery_log`, all with reason
`unsupported_action_type`, logged since 2026-07-10 at about 5,760 per day.

Cause: the tick selected every active `poll`/`schedule` row, including the
`company_daemon_wake` rows owned by `daemon_scheduler`. It then logged a skip
for each one on every 15-second tick. The same query used
`ORDER BY updated_at LIMIT 25`, and a skipped row never updated `updated_at`.
So 25 not-due or daemon rows could permanently starve real `create_task`
subscriptions.

A second flood path: a failed task insert never moved the interval watermark.
A broken subscription therefore wrote an error row and a governance event on
every tick.

Both are fixed below. The existing 147k rows are left in place; deleting them
is an operator decision.

## Current behaviour (after this change)

There are two loops over `company_trigger_subscriptions`.

1. **Trigger delivery** (`src/company_os/trigger_delivery.rs`).
   - **Selection.** It selects only *due* `create_task` rows, least recently
     attempted first (`DUE_SUBSCRIPTIONS_SQL`).
   - **Interval gate.** The gate keys on the last *attempt*, not the last
     success. That covers success, error, quiet, notified and invalid-check
     attempts.
   - **No-check behaviour.** A subscription without a `check` behaves as before.
2. **Daemon scheduler** (`src/company_os/daemon_scheduler.rs`).
   - **Selection.** It loads cron rows with action `company_daemon_wake`, as
     before.
   - **Before waking.** A due occurrence now runs the subscription's check
     first.

## The check

The check is an optional `filter_spec.check` block. Daemons author it as a
`check:` key in `DAEMON.md` frontmatter. The installer validates it and copies
it onto schedule triggers only.

```json
{
  "check": {
    "schema": "hsm.company_os.trigger_check.v1",
    "probe": { "kind": "ledger_count", "query": "tasks_overdue", "args": { "older_than_hours": 24 } },
    "escalate_when": { "op": "gt", "value": 0 },
    "on_change_only": true,
    "notify": { "target_id": "<operator notice target id>" }
  }
}
```

`on_change_only` defaults to `true`. `notify` is optional.

### Probes

Probes are a fixed allow-list in Rust (`src/company_os/trigger_check.rs`).
There is no arbitrary SQL. Each probe runs in its own read-only tenant
transaction, so a failing probe cannot poison the caller's write transaction.

| query | counts |
|---|---|
| `tasks_overdue` | open tasks whose `tasks.due_at` is more than `older_than_hours` in the past |
| `tasks_in_state` | tasks in `args.states` (1–16 lowercase state names) |
| `approvals_pending` | `company_approval_requests` still `pending` after `older_than_hours` |
| `trigger_errors` | `company_trigger_delivery_log` `error` rows since the previous check |
| `memory_entries_since` | `company_memory_entries` created since the previous check |

- **First check.** On a first check, "since the previous check" means the
  last 24 hours.
- **Count saturation.** The count saturates at 10,001.
- **Fingerprint.** The fingerprint is a SHA-256 of the sorted matching ids.

### Decision rules

The rules live in `crates/company-os-core/src/trigger_check.rs`, which is pure
and tested without a database.

- If the condition does not hold, the outcome is quiet (`below_threshold`) and
  the reported set is cleared. A later recurrence therefore reports again.
- If it holds for the exact set already reported and `on_change_only` is set,
  the outcome is quiet (`unchanged`).
- If it holds and `notify` is configured, the outcome is notify. Otherwise it
  is escalate.
- If the probe fails, the outcome is escalate. A repeat of the *same* error
  text with `on_change_only` is quiet (`same_probe_error`). A different error,
  or a recovery followed by the error again, escalates again.
- If the check block is invalid, nothing escalates.
  - **Delivery loop:** the error is logged once per distinct message.
  - **Daemon scheduler:** the error lands in `last_error` and the watermark
    advances.
  - Install-time validation rejects invalid blocks in both creation paths:
    `connectors.rs` and the daemon install.

### State and receipts

**`company_trigger_delivery_state`** (migration `20261006010000`, renumbered from the duplicate `20261001100000`) holds one row
per subscription: the attempt watermark plus the check state.

It is a side table, not new columns on the subscription, for two reasons:
- `company_trigger_subscriptions` is a whole-row snapshot projection
  (`20260809181000`). `ADD COLUMN` would drift every row from its ledger.
- Every UPDATE of a subscription appends a snapshot event.

It has no row-level security, matching its parent table and the delivery log.
The scheduler tick reads it across companies without a tenant context.

**Receipt policy:**

| Outcome | What is written |
|---|---|
| Quiet | The state row only, plus one `quiet` delivery-log row when the subscription enters quiet. No governance event. |
| Escalate | Exactly what a fire wrote before, plus the check summary appended to the task specification. |
| Notify | One gateway outbox row with the gateway's own event and governance receipt, plus one `notified` delivery-log row. |

The delivery-log outcome CHECK now allows `quiet` and `notified`.

**Daemon wake events** carry only `{query, outcome}` from the check. The wake
event is hashed into the wake's coalescing key, and a timestamp or count would
stop racing fires of one occurrence from coalescing. The full evidence is in the
state row.

### Notify (phase 2)

**Registering a target.** An active human owner/admin registers an *operator
notice target*: an existing `company_gateway_threads` row on telegram, slack,
discord or email. Migration: `20261001101000`.

- `POST /api/company/companies/:id/operator-notice-targets` with
  `{thread_id, label}`.
- `GET` on the same path lists targets.
- `POST .../:target_id/revoke` revokes one.
- Model-backed agents are excluded (`adapter_type IS NULL`).

**What a check can reach.** A check names a target id and never an address.

**Delivery path.** `deliver_check_notice` calls the gateway's
`queue_outbound_tx`, which was extracted unchanged from `post_outbound`. So
connector policy, idempotency, thread binding and approval apply as they do
for HTTP callers:
- Email always produces a pending approval.
- Chat platforms follow `send_requires_approval`.

**Idempotency.** The idempotency key is per checked occurrence, so a retry
reuses the queued row.

**Rate limit and quiet hours.** `notify` takes two optional settings:
- `min_interval_minutes`: default 60, at most 10,080.
- `quiet_hours`: `{start_hour, end_hour, utc_offset_minutes}`. The window may
  wrap past midnight. There is no company timezone column, so the offset is
  explicit.

A notice due inside either window becomes quiet with reason
`notify_deferred`. The new set is not marked reported, so the first check
outside the window sends it. For a daemon, that means the next cron occurrence.

Escalations are not rate-limited, because the dispatch gates already throttle
tasks.

Basis: gated, less frequent suggestions were preferred by 80–90% of users,
against 47% for an aggressive variant (Chen et al., CHI 2025,
arXiv 2410.04596). Model-initiated task switching was the strongest predictor
of performance decline (Lepine et al., arXiv 2505.10742).

**Failure.** If the notice cannot be queued, the caller escalates instead. A
broken notice path never hides work.

## Phases

0. Measurement. Done; findings above.
1. Pure decision core, probes, state table, hooks in both loops, and the two
   flood fixes. Done.
2. Notify through the gateway, gated on registered operator notice targets.
   Done.
3. `http_probe`, once an egress policy owner exists. That owner is shared with
   the wait poller, which fails `http_probe` closed for the same reason. Open.

## Verification (2026-10-01)

- **Core decision rules.** `crates/company-os-core` `trigger_check` passes 13
  unit tests, run in an isolated scratch crate.
  - Mutation check: disabling the `unchanged` rule turns
    `same_set_escalates_once_then_stays_quiet` red.
- **`DAEMON.md` `check:` parsing.** `src/company_os/work_packages.rs` passes 13
  unit tests, including 3 new ones, run in an isolated scratch crate.
  - Mutation check: dropping `contract["check"]` turns
    `daemon_check_is_validated_and_reaches_schedule_triggers` red.
- **Migrations.** All 460 migrations replay into a fresh `_sqlx_test_` database.
- **SQL behaviour.** A rolled-back psql script checked:
  - the due-row prefilter: daemon rows are excluded, and the interval is
    honoured;
  - all five probe queries;
  - the new CHECK constraints;
  - the partial unique index on active targets;
  - the revocation constraint;
  - row-level security isolation of notice targets.
- **Root crate.** `cargo check --offline --lib --bin hsm_console` passed on the
  feature sources. Two later edits were not re-checked because of disk
  pressure: the `daemon_headline` frontmatter skip and the removal of two
  unused items.
- **Not run.** The new `#[sqlx::test]` tests in `trigger_delivery.rs`,
  `daemon_scheduler.rs` and `operator_notice.rs` have not run. The root crate's
  `cfg(test)` build does not fit on the 16 GiB development machine. They need
  CI (`postgres-sacred-loops`).

## Out of scope

- Arbitrary SQL or LLM-evaluated checks. An LLM check is a worker run, and the
  escalate path already provides one.
- Changing auto-dispatch gating.
- Notices to anything other than a registered thread.
- Cleaning up the existing 147k `skipped` delivery-log rows.
