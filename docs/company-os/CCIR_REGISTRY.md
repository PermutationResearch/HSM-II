# CCIR Halt Registry

Bead: `hsm-doctrine-ccir-halt-registry-scm3` · Table: `company_ccir_conditions` · Module: `src/company_os/ccir_registry.rs`

A declared, per-company list of conditions that act when a matching escalation
envelope (`hsm.company_os.escalation.v1`) arrives. This replaces
halt-authority-as-env-var-folklore: `HSM_WORKER_KILL_GLOBAL` and
`HSM_FREEZE_MUTATIONS` remain as break-glass fallbacks, but the declared path
is a registry row the runtime consults and receipts.

## How it acts

A condition matches on escalation `reason` (and optionally `source`), with a
`min_streak` threshold for streak reasons. Actions are a closed set:

| Action | Effect |
|---|---|
| `advise` | Receipt the trip (`ccir_tripped` governance event); change nothing. |
| `raise_posture_elevated` | Raise the company risk posture to `elevated`. |
| `raise_posture_lockdown` | Raise the company risk posture to `lockdown`. |

Posture raising is the actuator by design: the risk-posture dial's existing
enforcement (the HITL floor in `should_pause`, the 423 `posture_lockdown`
dispatch gate) is what actually halts work, so a tripped CCIR halts through
the same receipted mechanism an operator would use. A trip may only **raise**
posture; lowering is always a human act on the governed posture endpoint. A
stored action that no longer parses fails closed as `raise_posture_lockdown`.

## Surfaces

- `GET  /api/company/companies/:id/ccir` — list conditions.
- `PUT  /api/company/companies/:id/ccir/:condition_key` — arm / retune /
  disarm (body: `reason`, `source?`, `min_streak?`, `action`, `armed`).
  Governed (policy-scope principal) and receipted in both directions
  (`ccir_condition_armed` / `ccir_condition_disarmed`) — disarming a halt
  condition is exactly as consequential as arming one.
- `POST /api/company/companies/:id/ccir/ingest` — governed out-of-process
  envelope ingest; re-validates through `EscalationEnvelope::new`.
- In-process producers call `ccir_registry::trip_if_armed` after recording
  their escalation (wired: the agent tool-receipt streak site in
  `agent_hooks.rs`; its response carries `ccir_trips`).

## Recommended default set

These are **recommendations to arm per company**, not auto-seeded rows —
arming requires operator authority by design, and a migration that pre-armed
conditions would bypass exactly the gate the registry exists to enforce.

| condition_key | reason | source | min_streak | action |
|---|---|---|---|---|
| `projection-failure-streak` | `consecutive_failure_streak` | `beads_projection_reconciliation` | 5 | `raise_posture_elevated` |
| `tool-failure-streak` | `consecutive_failure_streak` | `agent_tool_receipts` | 4 | `raise_posture_elevated` |
| `close-contract-violation` | `close_contract_violation` | `subagent_settlement` | — | `raise_posture_lockdown` |
| `sla-watch` | `sla_deadline_elapsed` | `task_sla` | — | `advise` |

Rationale: projection and tool streaks are noisy enough that the first action
is heightened review, not a halt; a subagent whose close block claimed
authority its role does not hold is a governance breach and stops the line;
SLA slips are operator information.

## Un-halting

There is deliberately no `ccir_untrip`. A trip raises posture; recovery is an
operator lowering the posture through
`PUT /api/company/companies/:id/risk-posture` (governed, receipted), after
which dispatch resumes. The trip, the raise, and the lowering are three
separate receipts an audit can line up.
