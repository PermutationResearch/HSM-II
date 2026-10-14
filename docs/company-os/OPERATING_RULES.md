# Company OS Operating Rules

Three rules every Company OS company runs on. Each names a failure that killed
companies in the YC-Bench simulation (see the README section "What Makes This
Hard") and the one mechanical check that prevents it. The runtime enforces all
three. An agent does not have to remember them, because the gate refuses the
work.

| Rule | Failure it prevents | Check | Enforced at | Refusal code |
|---|---|---|---|---|
| Adversarial-client spiral | Accepting more work from a client whose earlier work failed, until failures cascade | Check failure history on every new task | Task admission, fresh checkout and readiness | `counterparty_failure_history` |
| Memory loss | Acting on a stale picture after the context was wiped (re-hiring, re-accepting, re-running) | After any wipe, read the current state before doing anything | Governed tool admission (`agent-hooks/admission`) | `state_readback_required` |
| Split staffing | Spreading agents across concurrent tasks so none finishes on time | Put everyone on one task at a time | Task admission, fresh execution checkout | `agent_at_task_limit` |

Code: `crates/company-os-core/src/operating_rules.rs` (ledger queries),
`crates/company-os-core/src/task_admission.rs` (rules 1 and 3),
`src/company_os/agent_hooks.rs` (rule 2).

## 1. Adversarial-client spiral: check failure history on every new task

A task is linked to a customer through `customer_requests(customer_id, task_id)`.
On every fresh admission (checkout or readiness selection), admission looks at
the customer's other tasks. If any of them failed, the new task is refused with
`counterparty_failure_history`.

"Failed" has one definition, shared with trigger rules: a task settled `done`
or `closed` whose latest terminal run is `error` or `waiting`
(`step_policy::derive_outcome`). A cancelled task is not a failure. A task
linked to no customer is not checked.

The block holds for every later task from that customer, with no expiry. The
one way past it is a recorded operator decision: a `release` override on the
task (`company_flywheel_admission_overrides`), which is receipted like any
hold or release. Renewing a lease that was already granted is not re-checked.

## 2. Memory loss: after any wipe, read the current state first

A harness reports a context wipe (compaction, resume, or clear) for the task
the agent holds:

```text
POST /api/company/companies/{company_id}/agent-hooks/context-reset
     {"schema":"hsm.company_os.agent_hook.context_reset.v1","company_id":…,"task_id":…,"source":"compact"}
```

From then on, `agent-hooks/admission` refuses that agent's governed tool calls
on that task with `state_readback_required` until the agent reads the state
back:

```text
POST /api/company/companies/{company_id}/agent-hooks/state-readback
     {"schema":"hsm.company_os.agent_hook.state_readback.v1","company_id":…,"task_id":…}
```

The readback endpoint returns the task's ledger-derived handoff brief (verified
facts, unverified assumptions, open refusals, artifacts touched, next pending
decision). It records the SHA-256 of what it delivered in
`agent_context_continuity`, so a readback is always evidence of state that was
actually handed over. Both calls require the caller's live task lease, and both
write a governance event (`agent_context_reset`, `agent_state_readback`).

The repo's hooks do this automatically. `.codex/hooks/post_compact_reread.py`
runs on `SessionStart` for compact, resume, and clear. On a governed task it
reports the wipe, reads the state back, and prints it into the agent's context.
If that fails, the PreToolUse hook (`company_os_governance_hook.py`) gets
`state_readback_required`, reads the state, and denies the call with the state
in the denial, so the retried call is admitted.

Limit: the server cannot see a harness's context window. A harness that never
reports a wipe is never gated. A fresh session (`startup`) is not treated as a
wipe.

## 3. Split staffing: everyone on one task at a time

A fresh execution checkout is refused with `agent_at_task_limit` when the
requested agent already holds `max_active_tasks_per_agent` live leases on other
tasks. A live lease is a task that is `in_progress`, has `checked_out_by` equal
to the agent (trimmed, case-insensitive), and has `checked_out_until` in the
future. An expired lease is abandoned work and does not count. Renewing the
lease you hold is not a second task.

`max_active_tasks_per_agent` lives on `company_autonomy_policies`. It defaults
to 1, accepts 1 to 64, and is set through the admission-control policy
endpoint (`max_active_tasks_per_agent`). Readiness selection is advisory and
does not count staffing.

The company-wide cap is still `max_concurrent_runs`. To put the whole company
on one task at a time, which is the simulation's winning pattern, set
`max_concurrent_runs = 1`.

## Changing a rule

These rules are fail-closed defaults (`GOVERNANCE.md`). Loosening one is a
policy change. Raise the per-agent limit, or release a specific task, through
the receipted endpoints above. Do not bypass the gate in code.
