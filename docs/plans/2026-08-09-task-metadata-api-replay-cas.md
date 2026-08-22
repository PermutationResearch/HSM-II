# Task Metadata API Replay/CAS Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Let task clients read the canonical replayed metadata/version and safely update task context
only when their event-log snapshot is still current.

**Architecture:** Keep `company_task_metadata_events` as the source of truth and `tasks` as the
operational projection. The HTTP context writer obtains the latest event row with a row lock, compares
an optional caller `expected_version`, then performs the existing projection update in the same
transaction; the database trigger remains the final append-only fence. A read endpoint returns replayed
metadata and its aggregate version without exposing mutation privileges.

**Tech Stack:** Axum/Rust HTTP handlers, PostgreSQL 16 replay function and SQLx integration tests.

---

### Task 1: Add the failing stale-writer regression

**Files:**
- Modify: `src/company_os/http_tasks/governance_adoption_tests/mod.rs`

Write a live PostgreSQL router test that creates a task, sends a context patch with
`expected_version: 1`, then retries with the same stale version. The first request must return
`aggregate_version: 2`; the second must return HTTP 409 with `code: task_metadata_version_stale` and
leave the task/event count unchanged. Run the focused test and observe the second request currently
passes because the body field is ignored.

### Task 2: Add the transactional metadata CAS

**Files:**
- Modify: `src/company_os/http_tasks.rs`

Add an optional positive `expected_version` to `PatchTaskContextBody`. After authorization, select the
latest metadata event for the task with `FOR UPDATE`, compare the requested version, and return a
structured conflict before the `UPDATE tasks` statement on mismatch. Return the new metadata
`aggregate_version` with successful context writes; preserve compatibility when the field is omitted.

### Task 3: Add a canonical replay read endpoint

**Files:**
- Modify: `src/company_os/http_tasks.rs`
- Modify: `src/company_os/http_tasks/governance_adoption_tests/mod.rs`

Register `GET /api/company/tasks/:task_id/metadata`. Resolve the tenant from the live task, call
`company_replay_task_metadata`, and return `{task_id, company_id, metadata, aggregate_version, deleted}`.
Add a test proving the endpoint returns the post-transition snapshot and version. Keep the endpoint
read-only and tenant-scoped through the task lookup.

### Task 4: Verify and document the boundary

Run:

```bash
bash scripts/cargo-reliable.sh test --test http_tasks -- --nocapture
bash scripts/cargo-reliable.sh test --test task_metadata_event_sourcing -- --nocapture
rustfmt --check src/company_os/http_tasks.rs src/company_os/http_tasks/governance_adoption_tests/mod.rs
git diff --check
node scripts/shared-tree-doctor.mjs --attribute
bash scripts/agent-red-squigglies.sh
```

Record any environment/database blockers explicitly; do not apply the unpublished migrations to the
shared database.
