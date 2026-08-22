# HSM-II Company OS Architecture Map — Audit and Corrections

Date: 2026-08-08

Architecture snapshot claimed by the map: `c2a49e0`

Claude-authored ledger/report commit: `e7257d82edae5b8f1b7f1991ff87100065c236b0`

## Scope and verdict

This review reconciles the complete 286-line architecture-map export, every file and structurally changed Bead in `e7257d8`, the implementation cited by its closure evidence, the ledger at that commit, and the current tree where later work has changed the answer.

The map is useful as an orientation document, but it is not reliable as a point-in-time source of truth. Several scale figures are reproducible, while important completeness claims are not. The highest-risk issue is the closure of `hsm-vmuz`: the implementation deliberately skips the publication check in environments that can still point at shared state. The Beads master-plan report also did not describe the ledger it committed.

## Blocking findings

### 1. `hsm-vmuz` was closed more broadly than the implementation enforces

The Bead requires a lane with an uncommitted or unpushed migration to be unable to apply it to the shared database. The guard in `crates/company-os-core/src/migration_provenance.rs` returns an empty blocked set when:

- the compile-time migrations directory is unavailable;
- the migrations directory is not inside a Git repository; or
- the repository has no `origin` remote.

Those are enforcement skips, not proofs that the target database is private. A released/source-less image or a no-origin working tree can still be configured to auto-migrate shared state. The valid residue repair and the tests for ordinary Git worktrees remain useful, but they do not satisfy the universal closure claim.

Action taken: `hsm-vmuz` was reopened through the governed Beads write lane. Re-closure now requires a fail-closed shared-state path or an explicit, verifiable private-database attestation, with tests for every currently skipped environment.

### 2. The Flywheel evidence parent was closed before its required live experiment matured

`hsm-agent-flywheel-operator-rollout-bat.1` was closed on the basis that its children were closed and 81 Flywheel unit tests passed. Its own ledger trail says the parent must remain open until a bounded, operator-approved near-tie randomized experiment has mature live results. The recorded `canary_maturity` verdict was failing, and the latest pre-closure notes say no live canary had been approved/activated or accrued results.

The unit suite is valid containment and machinery evidence. It cannot replace the acceptance requirement for prospective evidence, statistical/safety gates, operator approval, and rollback proof. The close comment also cites a pure `evaluate_assignment` test as proof that score/order cannot affect transactional admission; that test verifies slate containment, not a transaction-bound admission path.

Action taken: the parent was reopened. The landed implementation children remain closed historical work.

### 3. The LCM frontier-compaction epic was closed while learned guidelines remained dormant

`hsm-lcm-frontier-compaction-08o5` was closed because all six children were closed and their files existed on main. Open Bead `hsm-ogts` records the missing end-to-end connection: the producer was later wired, but `ingest_failure_pairs` and `load_active_rules` still had test-only callers and the LCM host defaulted to no active guideline rules. Its latest evidence also identifies an unresolved process-boundary design between the Company OS database and the processes constructing `LcmContext`.

Action taken: the epic was reopened. Re-closure requires the existing `hsm-ogts` proof from failure pair through ingestion/proposal/replay to an applied rule that changes a live admission outcome.

### 4. `hsm-w0g` has an append-only receipt that can become false on delayed retry

`company_reconcile_worker_dispatch_lifecycle_authority()` inserts one classification receipt with `ON CONFLICT (run_id) DO NOTHING`, classifying a currently fresh run as `classified_observational`. Its subsequent `UPDATE` accepts any existing receipt. If the same still-running record crosses the 24-hour threshold before a later invocation, the function can cancel it while the immutable receipt continues to say `classified_observational` instead of `cancelled_stale_observational_without_outcome_inference`.

The existing replay test immediately repeats the function; it does not exercise a before/after-threshold retry.

Action taken: `hsm-w0g` was reopened with the exact delayed-retry regression and receipt/action consistency requirement.

### 5. The Beads report and its committed ledger are inconsistent

The report says “228 beads, 186 closed” and “All 42.” The ledger committed by the same commit contains:

- 232 total records;
- 186 closed;
- 45 actionable non-closed records;
- one tombstone, for 46 records whose status is not `closed`.

The 42-row table omits three open Beads added by the commit itself:

- `hsm-reason-code-catalog-log-schema-contract-6s30`
- `hsm-run-fork-branching-exw.1`
- `hsm-agent-instruction-digest-run-receipt-7yq8`

It also renders `hsm-7fu3` as P3 after the same commit changes the ledger priority from P3 to P1.

Action taken: `claudedocs/BEADS_MASTER_PLAN.html` now carries a prominent post-publication audit notice and links to this correction record. The original body remains intact as historical analysis rather than being silently rewritten.

### 6. The architecture map labels a live diff-review surface as a gap

At `c2a49e0`, all of the following were already tracked:

- `web/company-console/app/components/workspace/WorkspaceDiffReviewPanel.tsx`
- `web/company-console/app/components/workspace/workspace-diff-review-model.ts`
- browser, contract, bundle-budget, and model tests under `web/company-console/scripts/`

The panel requires company, task, run, and artifact identifiers and offers both Unified and Split views over a broker-authoritative artifact. Commit `ee82a3e` had already bound this review surface to broker artifacts. The map's statement that no task/run-scoped split/unified viewer exists is false for its claimed snapshot.

### 7. The five-phase loop is an architectural model, not proven universal enforcement

The map says every task, goal, inbound message, and heartbeat traverses Signal → Frame → Execute → Gate → Compound, with hard entry/exit conditions and repair re-entry. The repository does not evidence that as one universally enforced state machine.

The later explicit telemetry implementation in `src/control_loop_metrics.rs` records `Phase::Execute` as the only phase with a production emitter. Signal, Frame, Gate, Compound, and Repair are marked unwired. This later code does not make the snapshot wrong by itself; it makes the evidentiary gap explicit. The map should describe the five phases as the intended operating model and distinguish individually enforced controls from end-to-end phase traversal.

The snapshot also allowed task creation without an owner and merely warned on an unrecognized checkout actor. That directly contradicts the claimed universal hard Signal exit “owner assigned.” No source evidence was found for the map's separate statement that exactly two consecutive failures automatically escalate every work item.

## Important corrections and stale claims

### Unified company search

“No single search” was a defensible snapshot gap, but it is stale in the current tree. Commit `08012ac` added:

- `src/company_os/company_search.rs`
- `web/company-console/app/api/company-search/route.ts`
- `migrations/20260807130000__company_unified_search_indexes.sql`

### `skills-lock.json` is an inventory lock, not an enforced promotion gate

The map says promoted skills are hash-locked and a changed hash must pass the gate again. At `c2a49e0` and in the current tree, repository search finds documentation/inventory references but no runtime or CI consumer that reads `skills-lock.json` and enforces re-review. Governed trace promotion writes verified skills to Postgres without consulting the lock file.

The file is still useful provenance for vendored third-party skills. The enforcement statement must be framed as an intended/documented contract until a real consumer and refusal test exist. The README carries the same overclaim.

### The new instruction-digest Bead cited the wrong runtime path and duplicated existing native-worker evidence

`hsm-agent-instruction-digest-run-receipt-7yq8` said `list_agent_markdown_instructions` reads instruction bytes at run time and feeds them to the prompt. That function is called by an inventory endpoint and returns only path, name, size, and modification-time metadata. It does not read content and is not the worker prompt path.

The native execute-worker already builds the final prompt in `http_worker.rs`, stores `prompt_raw` and its SHA-256 `prompt_digest` in a versioned `NativeWorkerExecutionEnvelope`, persists the envelope on `agent_runs`, verifies it on resume, and exposes a redacted digest through the run-read projection.

Action taken: the Bead was rewritten as a coverage audit across every production run surface. It now preserves existing native-worker evidence, extends only uncovered surfaces, and requires a versioned, domain-separated, length-delimited or equivalently injective encoding for filesystem components that actually enter a prompt.

### The other two new Beads needed implementable boundary contracts

`hsm-run-fork-branching-exw.1` required applying a winner's workspace delta and writing its PostgreSQL receipt “in one transaction” without defining the delta domain, immutable revision markers, or crash atomicity across VCS/filesystem and database state. Its acceptance now requires backend-specific revision/delta definitions and a crash-recoverable prepare/apply/settle protocol with exact replay/reconciliation tests; it no longer pretends a PostgreSQL transaction can atomically commit external VCS mutation.

`hsm-reason-code-catalog-log-schema-contract-6s30` measured literal `reason_code` sites correctly but expanded its catalog to semantically similar field families without a mechanically bounded emission contract. Its acceptance now requires a versioned machine-readable catalog and structured emitter API/field set before lint enforcement. Because it requires an observed green CI run, it now carries a blocking dependency on open CI-proof Bead `hsm-i75c`; local/config-only evidence cannot close that clause.

### Protected assignment is a narrower gap than the map implies

The snapshot already enforced principal/delegation checks and org-chart-bounded downward assignment for ordinary task mutations. What remained absent was a first-class protected-work classification/grant backend; the protected-assignment Console panel only held local component state and had no persistence API. The correct status is “ordinary assignment governed; protected-work-class grants are a gap.”

### Notifications are a gap; routines are not

Slack/Discord notification delivery was not implemented: the Console connector state was local-only, and the backend Slack catalog/OAuth foundation was not a notification delivery path. That part of the map is accurate.

The same row incorrectly says routines are not first-class. At the snapshot, `company_routines` already persisted schedules, triggers, environment/secrets, coalescing, and actions, while `company_routine_runs` persisted task/run references, environment snapshots, coalescing keys, receipts, status, timestamps, and history. Backend upsert, claim, coalescing, and run persistence also existed. The remaining gap was the local-only Routine Engine panel and incomplete broad action/UI history support. Routines were live/partial, not absent.

### Background-loop and tool counts need a defined counting method

The twelve named background tasks correspond to the maximum/default database-enabled boot shape, but not all are supervised uniformly. One execution-controller plus nine retained `WorkerSupervisor` handles, a separately spawned OAuth loop, and a separately spawned metrics reporter yields twelve. Database-disabled and per-feature configurations start fewer, and the last two are not owned by the common supervisor. “Up to twelve background tasks under DB-enabled defaults” is accurate; “spawns twelve supervised workers” is not.

The claimed 82 registered tools was not reproducible from the snapshot. The static native registry had 134 registration statements, three email-feature-gated, before dynamic MCP/ops/skill additions. Separately, the model-visible tool-selection ceiling is 40. The only exact 82 found was an older May runtime log, so the map conflates a historical runtime observation with current static registry size.

### Source reference

The map cites `TASK_OS_SYSTEM_MAP.md` at the repository root. The tracked file is `docs/company-os/TASK_OS_SYSTEM_MAP.md`.

### Scale and test figures

The following snapshot figures were reproduced: 3,472 tracked files, 936 Rust files, 228 migrations, 47 `src/bin/*.rs` binaries, 576 Company Console files, 262 distinct table names, 294 `CREATE FUNCTION` occurrences, and 185 `CREATE TRIGGER` occurrences.

Other figures need qualification:

- `src/company_os` contains 305 tracked Rust files and 274,982 tracked lines at `c2a49e0`; 306/~293,000 appears to include dirty working-tree content.
- Cargo metadata describes 19 snapshot workspace members. “16 workspace crates” is an undocumented exclusion of the root package, the Hermes bridge, and the native package.
- An explicit snapshot scan for Rust `#[test]`, `#[tokio::test]`, and `#[sqlx::test]` attributes returns 3,787, including 1,063 `#[sqlx::test]` attributes. The map's 3,586/1,074 figures do not state a method and were not reproduced.

## Review of commit `e7257d8`

The commit changes only `.beads/issues.jsonl` and `claudedocs/BEADS_MASTER_PLAN.html`. Its ledger diff structurally affects 28 records: six additions and 22 modifications.

The material status changes are:

- five existing records closed: `hsm-agent-flywheel-operator-rollout-bat.1`, `hsm-lcm-frontier-compaction-08o5`, `hsm-q9sc`, `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.1`, and `hsm-w0g`;
- seven in-progress records returned to open/unassigned;
- `hsm-7fu3` raised from P3 to P1;
- six records added, including the closed `hsm-handler-owned-registry-contradiction-5w6j` and `hsm-vmuz` records, the in-progress `hsm-i75c`, and three open records.

Closure evidence and referenced implementation were inspected for the five existing closures plus the two closed records added by the commit. Four require correction: `hsm-vmuz`, `hsm-agent-flywheel-operator-rollout-bat.1`, `hsm-lcm-frontier-compaction-08o5`, and `hsm-w0g`, as described above. No closure-blocking defect was found for `hsm-q9sc` or `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.1`. The handler-owned registry choice is behaviorally sound, but its top-level contract comment still required the generic delegation revalidation that its documented admin/principal route classes intentionally do not use; this audit corrected the comment to the actual route-appropriate authority-check criterion.

This was a source/history/evidence review. Historical test commands quoted in Bead comments were not rerun as though they were fresh evidence.

The commit also records “TAKEN OVER FROM codex” comments on active `hsm-3c8`, `hsm-agent-flywheel-operator-rollout-bat`, and `hsm-run-fork-branching-exw` while leaving `assignee=codex`; the same stale assignee remained on several closed takeover records. The comments and operational ownership fields therefore contradicted one another at the committed snapshot.

The report's update box and body are also internally time-skewed. It announces the clippy and vendored-integrity repairs and the quality-ratchet handler-owned fix, while later sections still direct readers to perform those same repairs. It says `route_performs_no_mutation` is both present and absent, labels a closed Airflow child blocked, and computes branch divergence from an earlier intermediate head rather than the `a440069` head printed in its metadata (`c369b5d...a440069` is 30/18, not 30/14). These are historical-analysis defects in addition to the ledger-count and priority mismatch.

The remaining modified records carry comments, notes, priority, assignment, or in-progress/open state corrections. Their changes are internally representable in the ledger; the report's completeness and snapshot mismatch is the cross-record defect.

## Current-state qualifications

The architecture map is explicitly tied to `c2a49e0`, so later repairs should not be back-projected into that snapshot. At the time of this audit, the current tree has moved beyond several figures and gaps. In particular, unified search exists and control-loop emitter coverage is now explicit. Live database counts observed during the review were 229 migrations, 268 tables, 383 functions, 187 triggers, 495 agents, and 455 agents with `reports_to`; those values are runtime observations, not replacements for the historical snapshot.

## Verification record

The correction slice was checked with:

- `node scripts/verify-beads-ranking-consistency.mjs` — `ok: true`; informational output retained the pre-existing orphan-looking `.beads/.write.lock` warning.
- `node scripts/shared-tree-doctor.mjs --attribute` — 0 fatal, 1 warning for the unrelated unlanded `company-os-image.yml` workflow.
- `git diff --check` — passed for the full working tree.
- HTML audit-link/structural tag check — passed.
- `bash scripts/agent-red-squigglies.sh` — completed with one warning caused by unrelated onboarding/public-front-door changes already present in the shared dirty tree.

For the original audit/correction slice, no runtime behavior changed: the only Rust edit corrected a contract comment. No Rust, SQLx, or browser product suite is claimed as fresh verification for that original slice, and the onboarding browser smoke suggested by the unrelated red-squiggle warning was not run.

## Remediation progress after the audit

`hsm-w0g` was corrected and re-closed on 2026-08-08. Forward migration
`20260808100000__worker_dispatch_lifecycle_receipt_transitions.sql` preserves the applied
migration checksum while changing the receipt ledger from one row per run to one row per
run/action. Reconciliation now uses one captured timestamp, appends a stale-cancellation
action receipt before changing a delayed run from `running` to `cancelled`, and remains
idempotent on subsequent replay.

Fresh focused evidence for that remediation:

- `delayed_retry_appends_truthful_stale_cancellation_receipt` — 1 passed, 0 failed;
- complete `worker_dispatch_lifecycle_tests` module — 3 passed, 0 failed;
- `git diff --check` — passed;
- Beads drift — zero critical findings; ranking consistency — `ok: true`;
- shared-tree doctor — zero fatal findings. It warned that the new migration was untracked
  before commit and retained the unrelated default-branch workflow warning.

The first sandboxed test attempt failed because `sccache` was not permitted. The first
full-permission attempt compiled but all three tests failed before setup because
`DATABASE_URL` was absent. The successful runs used the repository's local PostgreSQL test
database. Pre-existing compiler warnings in unrelated modules remain visible in the test
output.

`hsm-vmuz` was also corrected and re-closed on 2026-08-08. The provenance checker no
longer treats absent source, a non-Git source directory, or a repository without `origin` as
successful evidence. Each environment now refuses pending versions unless the existing exact
version allowlist names them. No new database role, middleware, or general security layer was
added. The focused `company-os-core` migration-provenance suite passed 14/14.

The Claude/CNO closure sweep also completed three independently verifiable follow-ups:

- `hsm-hmd` re-closed after the runtime-grants check covered all 268 live tables and verified
  the exact legacy table/column privilege digest without adding another authorization layer;
- `hsm-7pr8` closed after live role inspection plus the privileged-role guard suite (7/7) and
  serialized VCS backend suite (53/53) proved the narrowed authority boundary;
- `hsm-lol` closed after its signed tenant transaction, server-issued confirmation nonce,
  economics-report append-only migration, grounding fixes, volume case, and digest comment were
  all tracked and clean. Fresh local PostgreSQL evidence passed 79/79 focused tests: 5 Scenario
  Lab economics, 73 workflow-economics, and one append-only report regression.

The first `hsm-lol` run was sandbox-blocked before database setup (`Operation not permitted`);
the permissioned rerun produced the behavioral result above. The test artifact was built after
the scoped sources, but a fresh relink is currently blocked by unrelated untracked
`candidate_effect.rs` work that calls a missing `execute_shadow_plan`; no fresh-compilation claim
is made for `hsm-lol`.

The other reopened Beads (`hsm-agent-flywheel-operator-rollout-bat.1` and
`hsm-lcm-frontier-compaction-08o5`) remain open; these remediations do not weaken or bypass
their acceptance evidence.
