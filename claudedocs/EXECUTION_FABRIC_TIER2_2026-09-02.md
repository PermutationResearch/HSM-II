# Governed execution fabric: Tier-2/3 backlog (2026-09-02)

Continuation of `EXECUTION_FABRIC_TIER1_2026-09-01.md`. Rows refer to the
ten-proposal audit. All work is uncommitted on
`integration/consolidate-2026-08-29`, alongside other in-flight changes.

## Row 1. Canonical execution envelope

- `AdmittedMutationEnvelope` (`src/company_os/http_ops.rs`) is what
  handler-owned admission now produces: tenant, actor, governance evidence,
  request identity (`EventProvenance`, minted when absent), and scope.
  `revalidate_mutation_admission_envelope_tx` returns it;
  `revalidate_mutation_admission_tx` is now a thin tuple wrapper so the 200+
  existing call sites are untouched. `attested_entry(origin)` and
  `correlation_hints()` let any entry point mint a `NormalizedExecutionIntent`
  from the identity admission already installed, instead of re-parsing
  headers and minting a second identity.
- Gateway (`src/company_os/gateway.rs`): inbound connector messages are now a
  canonical intent (`GATEWAY_INBOUND_OPERATION`, `EntryOrigin::Gateway`,
  target `External{platform, workspace:message}`, keyed by the gateway's
  existing dedup key, budget `NoSpend`). The receipt projection is stored on
  the `gateway_inbound_received` governance event. A message that cannot be
  normalized is refused with the intent error code.
- Scheduler (`src/company_os/http_ops.rs`, `http_worker/run_authority.rs`):
  `RunOrigin::Scheduler` carries an optional intent;
  `RunAuthority::scheduler_with_intent` feeds it through `into_parts`, so the
  run's envelope records `EntryOrigin::Scheduler{frontier_dispatch}` and the
  scheduler's actor attribution. `EntryOrigin::Scheduler` and `Gateway` are
  constructed in production for the first time. Reclaim deliberately passes no
  intent: it reuses the persisted envelope, and a concurrent in-flight change
  refuses a reclaim whose proposed intent differs from the persisted one.
- Still open: the `(String, Value)` tuple remains the shape most handlers
  destructure; budget is not yet part of the envelope; native and branch
  origins still carry no intent.

## Row 2. Task lifecycle

- Four raw writers now go through `task_state::transition_tx`: the replanner's
  obsolete-proposal cancel, approved retry, and redecomposition cancel, and the
  task checkout claim in `http_tasks.rs` (which tolerates "not open" as the one
  expected refusal). Ratchet lowered 51 -> 47.
- `TransitionError` converts into `sqlx::Error` so a refused transition
  surfaces as a protocol error rather than a silent zero-row update.
- Still open: 47 raw writers, mostly compound CTEs in the worker and
  settlement lanes, and the bulk branch-cancel in the replanner.

## Row 5. Execution protocol: pause verb

- `TurnCancellation` (`crates/hsm-agent-core`) gains a cooperative pause:
  `pause()`, `resume()`, `is_paused()`, `wait_while_paused()`. Cancellation
  always wins over a pause. `Turn` exposes the same verbs.
- `ProviderTurnExecutor` (`crates/hsm-agent-transport`) parks at its next
  boundary, before a model call or a tool call, with all pending state on the
  stack, emits `turn.paused`, and continues with `turn.resumed` when lifted.
  Nothing is committed to history while parked, so a cancel during a pause
  leaves no half-recorded exchange. Two new event kinds; neither is terminal.
- `Executor` (`crates/hsm-agent-runtime`) gains `pause` and `resume`;
  `RuntimeSession` and the conformance `MemoryExecutor` implement them.
- Tests: pause parks before the first provider call and resume completes the
  same turn with the expected event order; cancel while paused ends the turn
  with no provider call.
- Still open: the coding-worker lane runs a child process on the frame
  protocol, so its pause needs the "cooperative worker yield" the run-hold
  plan (docs/plans/2026-08-27-run-pause-resume.md) already names as step 4.
  The Company OS pause route still refuses a live worker honestly. WASI and
  MCP sidecars keep their own lifecycle traits by design.

## Row 6. Events as spine

- Migration `20260901050000__governance_events_provenance.sql`:
  `governance_events_stored` gains `causation_id`, `correlation_id`,
  `idempotency_key`, a BEFORE INSERT trigger that copies the transaction-local
  `hsm.event_*` settings (explicit values win), a partial index on
  correlation, and the `governance_events` view re-created with the new
  columns. No uniqueness on the key: one request writes several governance
  receipts. Every one of the 215 existing writers is covered without change.
- Telemetry and the quality ratchet: the audit called them same-transaction
  writers, not projections. On inspection, `company_extension_telemetry` is
  itself an append-only event stream with a derived heads projection in the
  same SQL function, and `company_quality_ratchet` is insert-only per
  raise/establish/release with the live bound computed by a SQL function.
  Both are already rebuildable from their own rows. No change made; the
  audit row is corrected.

## Row 7. Ledger / memory / artifacts

- Migration `20260901060000__memory_admission_receipts_run_binding.sql` adds
  `run_id` to `company_memory_admission_receipts`. `AdmissionProvenance` and
  `AdmissionReceipt` carry it; the arbitrator copies it from
  `MemoryWriteRequest.provenance.run_id`, which existed and was never
  populated. The worker's task-completion memory projection now sets it.
  Test: one bound and one unbound write produce receipts with and without a
  run.
- Still open: retention enforcement is a documented product decision, not
  touched.

## Row 9. Self-improvement artifacts

- Migration `20260901070000__company_skill_versions.sql`: one append-only row
  per change to a skill, written by an AFTER trigger on `company_skills`, so
  import, lifecycle edits, and trace2skill promotion all leave history with no
  Rust changes. Rows carry the declared version, lifecycle, governance class,
  content and body digests, the changed fields, the change kind, the actor,
  a contract snapshot, and the promotion evidence. Existing skills get an
  honest version-1 baseline. `src/company_os/skill_version_history.rs` reads
  history, the version current at an instant, and promotion history.
- Still open: candidates are hash-checked and role-gated, not signed; low
  leverage while Postgres roles gate them.

## Row 10. Identity spine

- `TraceContext` (`crates/hsm-agent-transport`): company, run, task, and
  correlation ids carried on every `ProviderAttempt`, bound once on
  `ProviderTurnExecutor` by the host, included in `model.call.started` and
  pause/resume events, and passed to `ToolExecutionJournal::admit/complete`.
  The Company OS journal refuses a trace whose run id differs from the run
  scope it holds. The AgentChat runtime binds `TraceContext::for_run`.
- Still open: `ToolContext` (what tools themselves see) is unchanged; the
  provider HTTP adapters do not forward the trace to vendors.

## Verification

(filled in after the test run)
