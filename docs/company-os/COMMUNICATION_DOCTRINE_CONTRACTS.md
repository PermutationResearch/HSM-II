# Communication doctrine contracts

Four shared vocabularies closing the gaps a review of field-manual message
discipline (FM 6-99-style reports, SIR/SITREP, ack ladders) exposed in
Company OS. The review's negative findings were adopted too: no line-number
notation (serde + `deny_unknown_fields` already deliver the guarantee), no
new 23-line universal template beside the existing wire contracts, no METL
artifact beside the canonical product path.

## 1. `hsm.company_os.escalation.v1` — the escalation envelope

**Module:** `company_os_core::escalation`

Before this envelope, three escalation sites each invented a shape:

| Site | Old shape | Now emits |
| --- | --- | --- |
| Beads projection health (`flywheel_selector.rs`) | `failure_alarm: bool` at streak ≥ 5 | `escalation` field beside the kept `failure_alarm` |
| Agent-hook receipts (`agent_hooks.rs`) | `escalation_reason` string at streak ≥ 2 | typed `escalation` field; the repository hook validates it |
| Task SLA job (`http_ops.rs`) | `{"source":"scheduler"}` payload | the envelope as the governance-event payload |
| Subagent settlement (`subagent_delegation.rs`) | — (new site) | envelope on close-contract violations |

The envelope: `source`, typed `scope` plus `scope_id`, `reason`, optional
`streak` plus the triggering `threshold`, a bounded event/task `evidence`
pointer, and `requested_authority` (`advise`, `pause`, or `halt`) — all closed
sets. Every emitted envelope is recorded through the producer's existing
governance path before a CCIR acts on it. Thresholds stay site-owned (5 for
projections, 2 for tool receipts): the envelope standardizes the message,
not the judgment.

## 2. `AckLevel` — the acknowledgement ladder

**Module:** `company_os_core::ack`

`received → understood → will_execute → executing → executed`, with
`cannot_execute` reachable from any live rung. Boolean success collapses
these; the ladder keeps them apart. Two rules carry the safety weight:

- **`executing` means started, only started.** It is never read as
  "supervised" or "will finish", and any state built on it needs its own
  expiry (the `hsm-29im` "'starting' never expires" lesson).
- **Conversions from legacy vocabularies are explicit and may refuse.**
  `from_outbox_status` maps `prepared/executing/applied/refused` but returns
  `None` for `reconciliation_required` — an unknown outcome is reported as
  unknown, never rounded to the nearest rung.

Wired: agent-hook admission responses report `ack: will_execute`, receipt
responses report `executed`/`cannot_execute`, and the bead-outbox detail
projection reports the ladder reading of its operation status.

Timestamped rung history is deliberately deferred from this vocabulary-only
slice. Existing producer ledgers retain their event timestamps, but a shared
cross-producer `AckObservation` history and expiry-derived escalation require a
separate storage/liveness contract rather than pretending one response-time
field is a ladder history.

## 3. `hsm.company_os.subagent_close.v1` — the subagent close block

**Module:** `company_os_core::subagent_close`; enforcement in
`subagent_delegation::settle_subagent_spawn`.

A finished child declares: `completed`, `omitted`, `needs_confirmation`,
`executable`, and `declared_authority` (`read_only`, or `mutating` with
named domains). The child emits it as its last `subagent_close` run event;
settlement reads it, validates it, and checks the declared authority
against the role's lane (`SubagentRole::may_declare_mutation` — only
`worker`). A read-only role declaring mutation is recorded as
`close_violation` on the terminal receipt and raises the shared escalation
envelope.

The declaration is the child's claim, not ground truth — comparing it
against observed effects is a later slice. The ratchet is deliberate:
a missing close settles but is recorded (`close_missing: true`); requiring
it comes once producers emit it.

## 4. Event schema registry

**Module:** `company_os::event_schema_registry`

`run_execution_events`/`task_events`/governance payloads embed self-declared
`"schema": "…"` strings that nothing validated. The registry is the const
table of that vocabulary, enforced two ways:

- a source-scan test asserting every schema string a known producer file
  emits is registered (fail-closed, at test time);
- a warning at the run-event append choke point for unregistered strings
  from producers the scan does not cover (fail-open on purpose: refusing to
  record a committed fact over its label would put a worse hole in the
  ledger).

The check is one-directional — omit-but-don't-delete. Retired schemas stay
registered so old rows keep a named contract; the registry may exceed what
is emitted, never the reverse.

## Deferred

The thin degraded protocol (terse worker↔harness status for long-context /
drifting runs) is deliberately not built here. When it is, build it on
`hsm-hashline`'s anchor approach rather than importing radio notation.
