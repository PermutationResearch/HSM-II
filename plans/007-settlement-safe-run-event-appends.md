# Plan 007: Make Every Production Run-Event Append Settlement-Safe

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report — do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat bb136aaa..HEAD -- src/company_os/run_execution_events.rs src/company_os/step_events.rs src/company_os/step_events/tests.rs src/company_os/wait_poller.rs src/company_os/wait_poller/tests.rs src/company_os/external_adapter.rs src/company_os/external_adapter/tests.rs`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on a mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: HIGH
- **Depends on**: plans/005-workspace-ci-coverage.md
- **Category**: bug
- **Planned at**: commit `bb136aaa`, 2026-08-11

## Why this matters

`settlement_pending` is the fail-closed state used while an external close is unresolved; result-bearing run events must not become visible after that boundary. `run_execution_events.rs` already has a task-first, row-locking guarded append, but the public raw transaction helper is still called by step events, the wait poller, and the external adapter. Those callers can insert after settlement and bypass the protection that the HTTP route and run story rely on.

## Current state

- `src/company_os/run_execution_events.rs:180-220` defines `append_guarded_tx`: it locks the task when present, locks the matching run, rejects status `settlement_pending` with `run_events_settlement_pending`, and then delegates to the raw insert.
- `src/company_os/run_execution_events.rs:223-244` uses the guard for the pool-owned `append`, but exposes `pub async fn append_tx` whose body only delegates to `append_with_workflow_identity_tx` and performs no status guard.
- `src/company_os/run_execution_events.rs:246-301` exposes `append_workflow_tx` as `pub(crate)` and also delegates directly to the raw insert path.
- `src/company_os/step_events.rs:12,36-53` imports and calls `append_tx`.
- `src/company_os/wait_poller.rs:37-39,121-136` uses `append_workflow_tx` when a workflow frame exists and `append_tx` otherwise.
- `src/company_os/external_adapter.rs:889-895` wraps `run_execution_events::append_tx` after its own task-fence logic.
- `src/company_os/run_execution_events.rs:518-609` already maps the guarded endpoint’s settlement error to HTTP 409, and the inline tests around `:864-927` cover the task-first settlement race. The missing coverage is production helper-level use of the same guard.

The raw insert is still useful inside the module’s own tests for constructing an uncommitted terminal snapshot; that test-only setup must not remain callable from production modules.

During verification, the current untracked extension-token migration had a test-environment schema defect: its run foreign key used `(id, company_id)` while `agent_runs_stored` is keyed for tenant references as `(company_id, id)`. The migration was corrected to that existing key order; this does not change the settlement state machine or run-event schema.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Rust formatting | `cargo fmt --all -- --check` | exit 0 |
| Focused library tests | `bash scripts/cargo-reliable.sh test --lib run_execution_events` | all matching tests pass |
| Step/wait/external tests | `bash scripts/cargo-reliable.sh test --lib step_events` and the matching `wait_poller`/`external_adapter` filters | all matching tests pass |
| Full root library regression | `bash scripts/cargo-reliable.sh test --lib` | exit 0; existing warnings are reported |
| Static caller inventory | `rg -n 'append_tx|append_workflow_tx|append_guarded_tx|append_insert_tx' src/company_os/{run_execution_events.rs,step_events.rs,wait_poller.rs,external_adapter.rs}` | raw helper appears only in the private implementation/test setup; production helpers call guarded APIs |
| Shared-tree preflight | `node scripts/shared-tree-doctor.mjs` | zero fatal findings |

## Scope

**In scope**:

- `src/company_os/run_execution_events.rs`
- `src/company_os/step_events.rs` and its tests
- `src/company_os/wait_poller.rs` and its tests
- `src/company_os/external_adapter.rs` and its focused tests
- A narrowly scoped static/source contract test if privacy alone cannot make the caller inventory machine-checkable

**Out of scope**:

- Changing the `settlement_pending` database state machine or migration history.
- Changing `execution_log` (it is a different task-event ledger and is not this finding).
- Weakening the endpoint’s HTTP 409 behavior or hiding terminal result data.
- Refactoring unrelated run/workflow modules or altering event payload schema.

## Steps

### Step 1: Split the raw insert from the guarded APIs and close its visibility

Rename the current raw implementation to a private helper such as `append_insert_tx`. Keep its sequence allocation, payload normalization, workflow identity, and insert SQL unchanged. Make the public-in-crate API the guarded variant; introduce a guarded workflow variant that performs the same task/run status checks before calling the private insert. Preserve the existing `RUN_EVENTS_SETTLEMENT_PENDING_CODE` error so the endpoint mapping and tests remain stable.

Use one clearly documented guard as the authority. If a caller already holds the task lock, verify that re-locking in the same PostgreSQL transaction preserves the existing lock order and does not create a new run/task deadlock; if it does not, introduce a narrowly named “after validated fence” API that still checks the run status and is callable only by the already-fenced module. Do not make the raw insert `pub` or `pub(crate)` merely to avoid updating callers.

**Verify**: `cargo fmt --all -- --check` and the static caller inventory → formatting passes and no production module imports the private/raw helper.

### Step 2: Route step, wait, and external adapter writes through the guard

Update `append_step_event_tx` to call the guarded API. Update `append_sensor_event_tx` to use the guarded workflow API when a workflow identity exists and the guarded non-workflow API otherwise. Update `append_external_event_tx` after its existing task-authority fence; preserve its error conversion and transaction ownership.

Keep the current task-first/run-second lock order. Do not move the external adapter’s authority fence below event insertion, and do not add a second event ledger.

**Verify**: the focused step, wait-poller, and external-adapter test filters → all pass; `rg` shows no raw production call sites.

### Step 3: Add regression tests for every helper family

Add focused SQLx tests following the existing `#[sqlx::test(migrations = "./migrations")]` patterns in `src/company_os/step_events/tests.rs` and the run-event tests. For a task-bound and an unbound run where applicable, set the run to `settlement_pending`, invoke the production helper, and assert:

- the helper returns the settlement error;
- no new `run_execution_events` row exists; and
- `agent_runs.next_event_seq` is unchanged.

Cover the workflow-identity branch, the wait/sensor branch, and the external adapter wrapper. Retain the existing inline raw-insert setup only where it deliberately constructs an uncommitted event for the single-snapshot read race; document that it is a private test fixture and cannot be imported by production modules.

**Verify**: focused helper tests and `bash scripts/cargo-reliable.sh test --lib run_execution_events` → all new and existing tests pass.

### Step 4: Run workspace and scope checks

Run the workspace compile gate from Plan 005 if available, then the full root library test. Inspect the diff for accidental public visibility, event SQL changes, or lock-order changes.

**Verify**: all applicable commands in “Commands you will need” pass; `git diff --check` passes; `git status --short` shows only Scope files plus the plan-index update.

## Test plan

- Guarded append accepts a running run and preserves event sequence/payload behavior.
- Step-policy append rejects `settlement_pending` and leaves no event/sequence side effect.
- Sensor append rejects both workflow and non-workflow settlement-pending runs.
- External adapter append rejects settlement-pending after its authority fence.
- Existing endpoint race test still waits behind the task lock and returns HTTP 409.
- Existing single-snapshot result-withholding test still hides terminal payload data.
- Static inventory ensures no production caller can depend on the raw helper.

## Done criteria

- [ ] The raw run-event insert is private to `run_execution_events.rs`.
- [ ] All production step, wait-poller, workflow, and external-adapter appends use a guarded API.
- [ ] Guarded workflow appends preserve workflow identity and lock ordering.
- [ ] Settlement-pending regressions prove no event or sequence side effect for each helper family.
- [ ] Existing endpoint/snapshot semantics remain green.
- [ ] Formatting, focused tests, root library tests, and scope checks pass, with blockers reported honestly.
- [ ] No files outside Scope are modified.
- [ ] `plans/README.md` status row is updated.

## STOP conditions

Stop and report back if:

- a production caller truly requires an unguarded append after settlement; first obtain an explicit state-machine decision rather than adding an escape hatch;
- the existing task-first/run-second lock order cannot be preserved without a deadlock or race;
- a test relies on post-settlement raw insertion for behavior rather than controlled concurrency setup;
- a focused SQLx test fails because another session has broken the shared tree or migration setup;
- the proposed change alters event payloads, sequence allocation, or the endpoint’s 409 contract.

## Maintenance notes

Every new run-event producer must call the guarded API or a narrowly reviewed fence-preserving wrapper. Reviewers should search for raw insert visibility and verify that any new workflow producer carries its identity through the guarded path. The private raw helper may remain in the module for transaction-level tests, but it must never become a convenient cross-module API.
