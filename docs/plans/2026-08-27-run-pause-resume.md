# Run pause/resume: operator hold as a wait condition, not a new state

Bead: `hsm-run-pause-resume-design-wh2w`. Status: **approved 2026-08-27
("go with the ideal suggestions"): auto-resume expiry, 4h default /
7d cap, run-level only. Steps 1–3 and 5 are implemented; step 4 (the
cooperative worker yield) remains open and the pause route refuses a
live worker honestly until it lands.**

## Summary

Operator pause/resume does not need a new run state, a status-lattice
change, or a schema migration. The runtime already has a durable,
crash-safe park/resume mechanism — `deferred` +
`run_wait_conditions` + the sensor poller (landed for deferrable
sensors, bead `hsm-airflow-primitives-nwy.1`). The proposal is to add
one wait predicate, `operator_release`, plus a governed two-phase
yield path, and let the existing machinery do everything else.

## What already exists (verified against the tree)

- **Status authority** ([run_status.rs](../../src/company_os/run_status.rs)):
  the lattice is `idle | running | waiting | deferred |
  settlement_pending | success | error | cancelled`.
  `RunStatus::is_finished` is the single terminality authority
  (guarded by `scripts/check-run-status-authority.sh`). `waiting` is
  the **terminal** operator handoff — it stamps `finished_at` and
  routes through terminal settlement, which is exactly why it must
  never be reused for a resumable park (migration
  `20260731110000__run_wait_conditions.sql` documents this in its
  header). `deferred` is the non-terminal park that intends to
  continue.
- **Durable park record** (`run_wait_conditions`): one live condition
  per run (uniqueness is the anti-double-resume invariant), a
  **mandatory** `deadline_at` ("a sensor with no deadline is a hang
  with extra steps"), and a `run_generation` guard — the run's
  `next_event_seq` snapshotted *after* the park event — so a crash
  between park and resume can never double-admit the run.
- **Poller** ([wait_poller.rs](../../src/company_os/wait_poller.rs)):
  evaluates predicates on a backoff schedule; decisions are
  `Resume | Reschedule | ExpireDeadline | Abandon` from the pure
  decision layer in `company-os-core/src/wait_condition.rs`. Only
  park, resume, expiry, and abandonment append run events
  (a reschedule must not, or it would invalidate its own generation).
- **Admission wall**: `normalize_public_run_mutation_status` refuses
  public writes of `deferred` — "deferred is owned by the sensor
  lane" — because a caller who can set the status without writing the
  wait condition parks a run with no resume path. Any pause verb must
  go through the sensor lane, not through a status PATCH.
- **Predicates today**: `task_reaches_state`, `http_probe`,
  `workspace_artifact`, `human_approval`.

## Design

### 1. New predicate: `operator_release`

Add `WaitPredicateKind::OperatorRelease` to
`company-os-core/src/wait_condition.rs`. Verdict: `Satisfied` iff a
durable release record exists for the condition (see §3). Everything
else — scheduling, backoff, generation guard, single-live-condition,
deadline — is inherited unchanged.

*Correction found during implementation*: `run_wait_conditions` DOES
carry `run_wait_conditions_predicate_chk` (a closed predicate set,
further down migration `20260731110000` than the original survey
read). One additive migration
(`20260827030000__operator_release_predicate.sql`) extends the CHECK
to admit `operator_release`, in the house verify-drop-add-verify
pattern. No columns change and no backfill is needed.

The alternative of reusing `human_approval` (resume = approval
record) was considered and rejected: an operator hold is not a
governance approval, and folding it in would muddy both receipts and
the approval inbox.

### 2. Two-phase pause: request → yield → park

A running worker cannot be parked preemptively — it is mid-step, and
the sensor lane parks at step boundaries. Pause is therefore
two-phase, mirroring how `steer` already delivers operator input into
a live run:

1. **`POST /runs/:id/pause`** (governed): appends a durable
   `control` run event `pause_requested` with the operator reason and
   the hold deadline. Refused unless the run is `running` (a
   `deferred` run is already parked; terminal runs 409).
2. **Yield**: the worker loop checks for an unconsumed
   `pause_requested` event at its existing step boundary (the same
   seam that picks up steer text — the ToolReentry seam in the typed
   worker). On seeing it, instead of dispatching the next step it
   parks: writes the `run_wait_conditions` row with
   `predicate = operator_release`, appends `sensor_parked`, sets
   status `deferred`, releases the worker slot/lease.
3. If the run reaches a terminal state before the yield, the pause
   request is moot and is recorded as superseded — never an error.

Consequence to state plainly in the CLI: **pause is cooperative and
takes effect at the next step boundary**, not instantly. The instant
verb remains `task cancel`.

### 3. Resume

**`POST /runs/:id/resume`** (governed): writes the durable release
record for the live `operator_release` condition. The poller's next
evaluation sees `Satisfied` and resumes through the existing
generation-guarded path (`sensor_resumed` event, status back to
`running`, re-admission through the worker lane). No bespoke resume
path: resume-by-poller keeps the single door into re-admission.

Release record: a `sensor` run event (`operator_released`, with
actor + reason) is sufficient and keeps the evidence in the run's own
ledger; the predicate evaluator reads it by `condition_id`. A
separate table is not needed.

### 4. Deadline expiry policy (decision required)

Today `ExpireDeadline` fails the workflow frame
(`wait_deadline_expired`). For an operator hold, failing the run on
expiry turns "hold this for 2h" into a delayed kill.

**Recommendation**: on expiry of an `operator_release` condition, the
run **auto-resumes** with an `operator_hold_expired` event instead of
failing. The hold is a pause, not a gate; the deadline bounds how
long work may silently sit, and auto-resume preserves liveness.
Alternative (list for review): expire → `waiting` (terminal handoff)
so a human must re-dispatch; safer for holds placed *because
something looked wrong*, but it converts every forgotten pause into a
dead run. If both behaviors are wanted, `--on-expiry resume|handoff`
at pause time, defaulting to `resume`.

### 5. Governance and receipts

- Pause/resume are mutations: principal-gated like steer, owner/admin
  authority, `--confirm` in the CLI, `Idempotency-Key` registered
  (both routes are natural fits for `register_task_idempotency_tx`).
- Events (`pause_requested`, `sensor_parked`, `operator_released`,
  `sensor_resumed`, `operator_hold_expired`) all live in
  `run_execution_events`, so `company-os why RUN` and receipts tell
  the whole story with no new evidence surface.
- Spend: a parked run holds no worker lease and accrues nothing; the
  existing park path already releases the slot.

### 6. CLI surface (after the server lands)

- `company-os run pause RUN_ID --reason TEXT [--for 2h | --until TS]
  [--on-expiry resume|handoff] --confirm`
- `company-os run resume RUN_ID [--reason TEXT] --confirm`
- Both get `--dry-run` for free via `planMutations`.
- The operator-vocabulary entries that today list `pause` as
  unsupported flip to documenting the cooperative-yield semantics.
  `attach`/`signal` stay unsupported — they are different capabilities
  and stay honestly refused.

## Migration plan

None for the schema. Implementation order, each independently
landable: (1) core predicate + decision tests; (2) poller arm +
release-record evaluator; (3) pause/resume routes + admission +
idempotency; (4) worker yield at the step boundary; (5) CLI verbs +
vocabulary flip. Step 4 is the only one touching the worker loop and
carries the most risk; it can land last behind the routes returning
"no yield point support yet" for older workers.

## Test plan

Core decision table (park/resume/expire/abandon × generation drift);
poller integration with a fake clock; route admission (running-only,
409 on double pause, idempotency 409); worker yield under a live
fixture run; CLI contract tests. The `deferred`-related suites from
`nwy.1` are the template.

## Open decisions for review

1. Expiry policy (§4) — recommended: auto-resume, optional
   `--on-expiry`.
2. Maximum hold duration (proposal: default 4h, cap 7d — a cap is
   required because the deadline is mandatory).
3. Whether `task pause` (task-level, parks the active run and blocks
   re-dispatch) is wanted in the same slice or later. Proposal:
   later; run-level first.
