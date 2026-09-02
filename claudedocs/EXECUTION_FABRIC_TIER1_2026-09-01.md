# Governed execution fabric: Tier-1 fixes (2026-09-01)

Audit context: ten architecture proposals were checked against the tree. Four
already existed in substance (capability grants, leases and fencing, the
self-improvement pipeline, the ledger/memory/artifact split), four were partial,
two were missing. This change closes the four cheapest, highest-leverage gaps.
All work is uncommitted on `integration/consolidate-2026-08-29`.

## 1. Server-minted request identity

Before: causation and correlation were opt-in HTTP headers. A request without
`Idempotency-Key` wrote NULL provenance into every immutable ledger it touched.

Now (`src/company_os/event_provenance.rs`):

- `EventProvenance::from_headers` always returns an identity. Missing
  `X-Causation-Id` / `X-Correlation-Id` are minted server-side; malformed ones
  still fail closed.
- `idempotency_key` is `Option<String>`. The retry key is never minted: a
  minted key would defeat the `(company_id, idempotency_key)` unique index the
  key exists to enforce. `is_keyed()` gates the canonical
  `NormalizedExecutionIntent` path in `http_worker.rs`; unkeyed requests stay
  on the legacy path with their minted identity installed.
- `install_from_headers_tx` always installs. An absent key is installed as
  `''`, which every ledger trigger already reads as NULL.
- Correlation without a retry key is preserved instead of rejected as a
  "partial envelope".

## 2. Durable cancellation and bounded reclaim

Migration `20260901020000__agent_runs_durable_cancel_and_reclaim_dead_letter.sql`
adds `cancel_requested_at`, `cancel_requested_by`, `reclaim_refusals` to
`agent_runs` (unindexed; lease heartbeat stays HOT-eligible).

Cancel path:

- `runtime_control_http.rs` Interrupt / StopTask stamp the run row first
  (`request_durable_cancel_tx`), then try the process-local
  `run_steer::cancel`. Payload gains `delivery: "live" | "durable"`. A
  non-running run is refused with `run_not_running` and nothing is stamped. A
  repeat is idempotent (`first_request: false`, no restamp).
- `NATIVE_WORKER_LEASE_HEARTBEAT_SQL` returns `cancel_requested_at IS NOT
  NULL`. `NativeWorkerLeaseHeartbeat` exposes `cancel_requested()`; the
  heartbeat keeps renewing after observing it so the settlement still holds a
  valid lease.
- The worker `select!` gained a branch: cooperative `run_steer::cancel`, a
  15 s grace (`NATIVE_WORKER_CANCEL_GRACE`), then the host settles
  `NativeWorkerTerminal::cancelled` under the lease and projects the snapshot
  to `error` (the snapshot lane has no `cancelled` vocabulary).
- A dead worker with a cancel request is reclaimed normally; the first
  heartbeat tick (immediate) observes the request and settles it.

Reclaim path (`http_ops.rs`):

- The reclaimer was already default-on; the audit's "env-gated" note was wrong.
- Refused reclaims increment `reclaim_refusals`, fenced on the observed lease
  generation and on the lease still being expired. `NATIVE_WORKER_RECLAIM_SQL`
  zeroes the counter on success.
- At `HSM_NATIVE_WORKER_RECLAIM_MAX_REFUSALS` (default 5, clamp 1..100) the run
  is dead-lettered: `status='error'` with `meta.dead_letter`, a row in
  `automation_dead_letters` (kind `native_worker_reclaim`), the snapshot
  projected to `error`, an `execution_dead_letter` task event, a
  `native_worker_dead_letter` governance event, and the task moved
  `in_progress -> waiting_admin` through the task-state authority.

## 3. Context manifest ledger

Migration `20260901030000__company_context_manifests.sql` creates an
append-only `company_context_manifests` table (trigger-enforced, lane grants).

- `src/context_manifest.rs`: `ContextSectionStat` gains `omission_reason` and
  `source`; `company_task_llm_context_manifest_with_sections` records omitted
  sections with zero bytes and a reason; `rendered_digest` hashes the exact
  text handed to the model.
- `src/company_os/context_manifest_ledger.rs`: `record()` writes one receipt
  per assembly in its own tenant transaction.
- `GET /api/company/tasks/:task_id/llm-context?run_id=` records omissions
  (`disabled:HSM_VISION_ALIGNMENT_LLM_ADDON`, `no_agent_binding`, `empty`) and
  memory sources (`hybrid_search`, `recent_fallback:no_match`,
  `recent_fallback:search_error`), and returns `context_manifest_id`,
  `context_manifest_recorded`, `rendered_digest`. A failed receipt is logged
  and reported as `context_manifest_recorded: false`; it does not block the
  worker.

## 4. Task-state authority

- Migration `20260901040000__tasks_state_vocabulary_check.sql` closes
  `tasks.state` to `open, in_progress, blocked, waiting_admin, close_pending,
  done, closed, cancelled`, after checking live rows (the shared dev database
  holds only six of these).
- `src/company_os/task_state.rs`: vocabulary, `is_terminal`,
  `is_dispatchable`, the positive transition table, and `transition_tx`
  (row-locked, fenced on the expected source state, sets the
  `hsm.task_event_actor/_reason` GUCs the event-sourcing trigger reads). A test
  pins the Rust vocabulary to the migration text.
- `scripts/check-task-state-authority.sh` is a ratchet on raw `SET state=` task
  writers outside the module (high-water mark 51), wired into
  `.github/workflows/company-os.yml` next to the run-status guard. Existing
  writers migrate as touched; the dead-letter path is the first consumer.

## Verification

- `cargo check --lib`: clean apart from pre-existing warnings.
- Targeted run against a fresh sqlx test database (all migrations applied):
  29 passed, 0 failed. Covers event_provenance (9 unit), task_state (10 unit),
  context_manifest (3 unit), context_manifest_ledger (2 db), runtime-control
  interrupt live / durable / finished-run (3 db), reclaim dead-letter (1 db),
  and the pre-existing automation dead-letter regression (1 db).
- Each new migration dry-run in a rolled-back transaction against the shared
  dev database. First attempt failed: `agent_runs` is a retention view over
  `agent_runs_stored` with an explicit column list, so the migration now
  alters the base table and re-creates the view with the appended columns.
- `scripts/check-run-status-authority.sh`, `check-lease-hot-eligibility.sh`,
  and the new `check-task-state-authority.sh` all pass. `check-sqlx-bind-arity`
  reports three pre-existing violations in `outcome_radar.rs`, none in this
  work.
- Wider run (`auto_dispatch::tests`, everything matching `lease`, `heartbeat`,
  `dead_letter`): 94 passed, 1 failed. This run caught a real defect in this
  work: the reclaim path had widened the candidate struct that the fresh
  auto-dispatch scan also decodes, so the scheduler refused every dispatch
  with "no column found for name: run_id". Fixed by giving reclaim its own
  `ExpiredNativeWorkerCandidate`; the scheduler test passes again.
- The one remaining failure,
  `workflow_frames::lowering::tests::canonical_child_task_releases_capacity_and_reconciles_once`,
  fails on `company_wait_condition_events_version_uq` (a duplicate
  `(company_id, run_id, aggregate_version)` when a second wait condition is
  lowered on the same root run). That path calls `lower_queued_frame` directly,
  touches none of the modules changed here, and `wait_poller.rs` plus the
  workflow-frame tests are dirty from concurrent work in this tree. Not
  verified on a clean baseline: the disk has 7.8 GB free, too little for a
  clean-worktree build.
- Not applied to the shared dev database; the console applies migrations on
  start. Not committed.
- One unrelated fix: a concurrent edit added `lock_execution_intent_reservation_tx`
  to `http_worker.rs` using unimported `Transaction`/`Postgres`, which broke
  the build mid-run; the two types were fully qualified so the tree compiles.

## Not done here (Tier 2/3 from the audit)

- Promote `NormalizedExecutionIntent` to the shared envelope and route the
  Slack gateway through it; add causation/correlation to `governance_events`.
- Decide whether telemetry and the quality ratchet are projections; if so,
  make them rebuildable from events.
- Skill versioning with promotion history; a pause verb on the session
  executor; identifiers as typed parameters in the provider and tool crates.
- Migrate the 51 remaining raw task-state writers.
