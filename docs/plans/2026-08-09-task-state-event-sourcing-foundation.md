# Task State Event-Sourcing Foundation Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Make every Company OS task-state insertion, transition, and deletion produce a complete,
immutable, gapless, replayable event before the mutable `tasks` projection changes.

**Architecture:** Keep PostgreSQL as the storage engine and add a dedicated
`company_task_state_events` canonical ledger. `BEFORE INSERT/UPDATE/DELETE` triggers on `tasks`
append baseline, transition, and tombstone events in the same transaction; transition append checks
the previous aggregate version and state before allowing the projection write. Stable replay and
drift functions derive state exclusively from the ledger. This is a migration bridge: existing
writers continue to operate, but none can change task state without extending the canonical log.

**Tech Stack:** PostgreSQL 16 migrations and triggers, Rust/sqlx integration tests.

---

### Task 1: Specify the canonical ledger behavior with failing tests

**Objective:** Prove the desired event-first, immutable, version-checked behavior is absent.

**Files:**
- Create: `tests/task_state_event_sourcing.rs`

**Step 1: Write failing tests**

Add live PostgreSQL tests for:

1. task creation appends `task_state_baseline.v1` at aggregate version 1;
2. state mutation appends `task_state_changed.v1` before the projection changes;
3. forced ledger-insert failure rolls back the task-state update;
4. an event/projection predecessor mismatch refuses the next update;
5. replay returns the same state and version on repeated calls;
6. direct event update/delete is refused while company erasure still succeeds;
7. projection drift is reported from a forged owner-level append.

**Step 2: Run tests to verify RED**

Run:

```bash
bash scripts/cargo-reliable.sh test --test task_state_event_sourcing -- --nocapture
```

Expected: compilation succeeds and the first database test fails because
`company_task_state_events` does not exist.

### Task 2: Add the versioned append-only ledger and baseline

**Objective:** Establish one canonical version-1 baseline for every existing and future task.

**Files:**
- Create: `migrations/20260809100000__task_state_event_sourcing_foundation.sql`

**Step 1: Create the ledger**

Create `company_task_state_events` with explicit columns for tenant, task aggregate, gapless
`aggregate_version`, event/schema kind, previous and next states, actor, bounded reason/source
revision, and timestamp. Use `UNIQUE(company_id, task_id, aggregate_version)` and bounded/allowlisted
checks. Do not add a task foreign key: tombstones must outlive task deletion. Keep the company
`ON DELETE CASCADE` edge for supported tenant erasure.

**Step 2: Backfill existing tasks**

Insert one `task_state_baseline.v1` event at version 1 for each existing task, using its current
state as the explicit migration boundary. No pre-migration history is invented.

**Step 3: Install the task-insert trigger**

Install a `BEFORE INSERT` trigger that writes version 1 before a new task projection exists. Exact
task identity and initial state are stored in the event row.

### Task 3: Make every state transition event-first and version-checked

**Objective:** Ratchet all existing task writers behind one transactional event boundary.

**Files:**
- Modify: `migrations/20260809100000__task_state_event_sourcing_foundation.sql`

**Step 1: Install the transition trigger**

The `BEFORE UPDATE OF state` trigger locks/reads the latest ledger event, requires a consecutive
aggregate version and `latest.to_state = OLD.state`, appends `task_state_changed.v1`, then returns
`NEW`. If append or validation fails, PostgreSQL rolls back the projection update.

**Step 2: Install the tombstone trigger**

The `BEFORE DELETE` trigger appends `task_deleted.v1` unless deletion is part of company erasure.
The tombstone has `to_state = NULL` and becomes the terminal aggregate event.

**Step 3: Enforce immutability and privileges**

Reject direct `UPDATE`/`DELETE` on the ledger, permitting only the company-erasure cascade. Revoke
runtime `INSERT/UPDATE/DELETE`; grant bounded reads to runtime/read-only roles when those roles
exist. Trigger functions use fixed search paths and are not public-call mutation surfaces.

### Task 4: Add deterministic replay and drift comparison

**Objective:** Make the mutable task-state projection disposable and verifiable.

**Files:**
- Modify: `migrations/20260809100000__task_state_event_sourcing_foundation.sql`

**Step 1: Add replay**

Add `company_replay_task_state(company_id, task_id)`. Fold events in aggregate-version order,
requiring version 1 to be a baseline, every later version to be consecutive, and every transition's
`from_state` to match the accumulated state. Return state, version, and deletion status; malformed
history fails closed.

**Step 2: Add drift comparison**

Add `company_task_state_projection_drift(company_id)`. Compare every ledger aggregate with the
current `tasks` row and report missing projections, unexpected projections, state mismatches, and
clean matches. The function is read-only; applying a rebuild remains an explicitly privileged later
milestone.

### Task 5: Verify and document the bounded milestone

**Objective:** Prove the ledger contract and record its honest scope.

**Files:**
- Modify: `docs/company-os/world-model-and-intelligence.md`
- Modify: `tasks/todo.md`

**Step 1: Run focused verification**

```bash
bash scripts/cargo-reliable.sh test --test task_state_event_sourcing -- --nocapture
bash scripts/cargo-reliable.sh test --test append_only_event_ledgers -- --nocapture
git diff --check
node scripts/shared-tree-doctor.mjs --attribute
bash scripts/agent-red-squigglies.sh
```

**Step 2: Document scope**

State explicitly that task **state** is now replayable from the dedicated ledger, while task title,
specification, assignment, checkout, dependency, memory, goals, and agents remain mutable
projections or CRUD domains until their own event contracts land.

**Step 3: Commit**

Do not commit automatically in the shared tree. Stage only these exact files after checking
`git diff --cached --stat`, and commit only when the operator requests it.
