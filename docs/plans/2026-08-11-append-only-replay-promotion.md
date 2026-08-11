# Append-Only Replay Promotion Implementation Plan

> **For Codex:** Execute this plan locally and sequentially; the shared-tree constraint prohibits delegating or broadly staging concurrent work.

**Goal:** Promote the existing append-only event/replay migration wave into one coherent, tested commit with fresh-database and running-runtime evidence.

**Architecture:** Immutable event tables are the canonical history. Existing operational tables remain disposable read projections maintained transactionally by database triggers; replay functions, projection-drift functions, repair receipts, and version-bound checkpoints reconstruct and validate those projections. Historical rows begin with explicit migration baselines rather than invented pre-migration events.

**Tech Stack:** Rust, SQLx, PostgreSQL 16, PL/pgSQL migrations, Axum Company OS runtime, Node-based repository gates.

---

### Task 1: Establish the exact promotion manifest

**Objective:** Separate append-only/replay work and its dependencies from unrelated shared-tree changes.

**Files:** Inspect `migrations/`, `tests/`, `src/company_os/`, `docs/company-os/`, `scripts/`, and Cargo manifests.

1. Inventory tracked, modified, and untracked files.
2. Map every new migration to its SQLx test and runtime dependency.
3. Compare migration versions and names for duplicates or gaps.
4. Record the surgical commit manifest; exclude unrelated files.

### Task 2: Prove the migration chain from zero

**Objective:** Apply every repository migration in order to a fresh isolated PostgreSQL database.

**Files:** `migrations/*.sql`, migration-level SQLx fixtures.

1. Confirm the local PostgreSQL toolchain and server.
2. Create an explicitly named disposable validation database.
3. Run the repository migration chain without skipping migrations.
4. Fix the earliest causal migration failure and repeat from a fresh database.
5. Query `_sqlx_migrations` and event/replay catalogs to prove the expected head.

### Task 3: Run focused immutable-history tests

**Objective:** Prove append-only refusal, replay correctness, cache drift detection, checkpoint validation, schema evolution, tenant binding, and repair.

**Files:** `tests/*event_sourcing.rs`, `tests/*replay*.rs`, `tests/*snapshot_identity*.rs`, `tests/append_only_event_ledgers.rs`, and their direct dependencies.

1. Compile the focused SQLx integration targets.
2. Run them serially against disposable databases to avoid shared migration races.
3. Fix implementation or test failures at their cause.
4. Run Rust library checks and the repository drift gates.

### Task 4: Verify a running Company OS instance

**Objective:** Demonstrate that the application boots on the migrated schema and that an actual mutation appends immutable history while the projection and replay agree.

**Files:** `scripts/company-os-up.sh`, Company OS HTTP handlers, replay SQL functions.

1. Start Company OS with the isolated validation database and dedicated configuration.
2. Observe a successful health/readiness response.
3. Create or mutate a safe fixture through the runtime API.
4. Query its event head, replay result, projection row, and drift function.
5. Attempt an event rewrite and verify database refusal.
6. Stop only the validation process started for this task.

### Task 5: Create the surgical commit

**Objective:** Commit only the fully verified append-only/replay change set.

**Files:** Exact manifest established in Task 1 plus this plan and the task-trail evidence.

1. Run `git diff --check` and shared-tree attribution checks.
2. Stage only the manifest, preserving any foreign staged/index state.
3. Inspect `git diff --cached --stat` and the cached file list.
4. Commit with a message describing immutable history, replay, and projections.
5. Report the commit SHA and every verification result, including any remaining limitation.
