# OMP²-Inspired Execution Contracts Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Implement and verify the five agreed improvements: joined-system failure tests, consistent typed execution outcomes, resource-owned cancellation, revision-aware edits, and measured streaming performance.

**Architecture:** Deepen the existing Company OS execution interfaces. Keep PostgreSQL as company authority; do not introduce OMP's journal, a second runtime, a replacement shell, or a new UI. Preserve ToolRegistry policy, task/run generation fencing, admission/refusal receipts, and independent settlement authority.

**Tech Stack:** Existing Rust kernel/tools/transport crates, Tokio, SQLx/PostgreSQL, hsm-hashline, existing TypeScript executor and Node test tooling.

## Scope and completion evidence

The user requested the preceding five recommendations be well implemented.
Completing an isolated helper or this plan does not complete that objective.

### Evidence durability correction (2026-09-09)

All historical artifacts cited below under `/private/tmp` were checked and are
now unavailable. Their commands and reported counts remain historical narrative,
not inspectable evidence. They must not be used for qualification. New canonical
runner invocations publish exclusive JSON artifacts under
`docs/company-os/evidence/execution-contracts/`, with the artifact SHA-256 in the
filename. New streaming-baseline invocations use the same post-snapshot durable
publication path. No missing historical output has been reconstructed or fabricated.

Current durable artifacts:

- Canonical-run publication/provenance probe:
  `docs/company-os/evidence/execution-contracts/2026-09-09T21-43-28.573Z-b465ad43-f24a-4817-8e3d-b16d30e7af09-sha256-3225b2544c89f165a757fb818f2fa06c70fa0da057bab2e03af95ca19cd3ca05.json`
  (SHA-256 `3225b2544c89f165a757fb818f2fa06c70fa0da057bab2e03af95ca19cd3ca05`).
  The selected database case was blocked before launch because no disposable
  database was acknowledged; the artifact proves durable exclusive publication
  and records the isolated Cargo policy, not a behavioral pass.
- Current bounded streaming baseline:
  `docs/company-os/evidence/execution-contracts/2026-09-09T21-52-25.090Z-cf3e6cf1-712a-423c-b6be-8a492a2de788-sha256-81a68629964df34dc92641987a30f3861e0a6c28bff33a2d610644440a277078.json`
  (SHA-256 `81a68629964df34dc92641987a30f3861e0a6c28bff33a2d610644440a277078`).
  It records `sourceCoherent: true` and `observedContractsPass: true`; its own
  limitations and `releaseAuthority: false` remain authoritative.
- Reporter regression log (**30 passed**):
  `docs/company-os/evidence/execution-contracts/2026-09-10T01-48-57.421Z-52b267cf-4f50-47b6-80e7-17addefeb04b-sha256-3a5a176d6cecbbaa68ed1ac3d58b106386700ae1b56c90ddb396ddf09430f865.json`
  (SHA-256 `3a5a176d6cecbbaa68ed1ac3d58b106386700ae1b56c90ddb396ddf09430f865`).
- Typed executor/MCP regression log (**34 passed**):
  `docs/company-os/evidence/execution-contracts/2026-09-10T01-49-37.738Z-a03ca4f8-6445-49f4-815f-5117a02fe0ba-sha256-8863f10349359118f81e645b697a05b5dcb35855e016a9ab4de4aad7153093b2.json`
  (SHA-256 `8863f10349359118f81e645b697a05b5dcb35855e016a9ab4de4aad7153093b2`).
- Real macOS code-mode sandbox regression log (**16 passed**):
  `docs/company-os/evidence/execution-contracts/2026-09-10T03-13-48.667Z-e514dc9d-f9f4-4ffa-a100-47e8fe6569e1-sha256-d5fe4a613b20b15a12c5bc8303aeb2ad618db45265dd91ccee9f83632cd58610.json`
  (SHA-256 `d5fe4a613b20b15a12c5bc8303aeb2ad618db45265dd91ccee9f83632cd58610`).
  This suite required approved execution outside the restrictive outer command
  sandbox; the same command inside that outer sandbox failed and did not
  qualify.

| Requirement | Required evidence |
|---|---|
| Failure suite | Executable behavioral tests of actual dispatch, cancellation, editing, claim, settlement, and restore interfaces; failures/missing prerequisites must never count as passes |
| Typed outcomes | Fresh, journaled, replayed, spilled, and facade-projected results preserve execution certainty separately from cleanup; unknown external results cannot become ordinary retryable failures |
| Cancellation | Pause/resume never implies cancellation; owned work has bounded awaitable cleanup; missing cleanup confirmation remains visible and cannot grant new execution authority |
| Revision-aware edits | Read text and receipt identify one snapshot; explicitly supplied revisions are always enforced; competing cooperating writers cannot silently overwrite; new-file publication cannot clobber an intervening creation |
| Performance | Reproducible measurements on real streaming/projection paths, bounded retained memory, and measured changes only where a bottleneck exists; no imported OMP benchmark claims |

No automatic fuzzy rebase, blanket allocation prohibition, nightly migration,
embedded Python migration, terminal rewrite, or database cutover is included.

## Baseline (2026-09-08)

- Shared worktree has extensive unrelated changes. Inspect the scoped diff immediately before each edit and preserve overlapping work.
- Host free disk: 2.2 GiB. Root Rust test link requires 24 GiB under `scripts/cargo-reliable.sh`. Do not override this guard or delete user artifacts to force a build.
- `br show hsm-th1 --json`: foundation/adapter gates are closed; final cutover remains open. This work is consolidation, reliability, testing, and observability, not a second runtime.
- `node scripts/adapter-lifecycle-conformance.mjs --check`: passed source checks. Its generated adapter entries claim `integration_proven` although the command inspects strings, not runtime behavior. This cannot qualify joined-system behavior.
- `node --test scripts/company-os-terminal-settlement-integrity-contract.test.mjs`: 5 passed. This uses synthetic psql output to test reporting/gating, not database settlement behavior.
- Prior isolated PostgreSQL evidence is recorded in `docs/company-os/PGRUST_AUTHORITY_EVIDENCE.md`; it is not full application-level or full-schema restore qualification.

### Test interfaces used for implementation

The TDD skill requires confirmation before adding tests at a seam. The listed
interfaces are production dispatch/receipts, `TurnCancellation`/`Agent`, owned
process execution, public file read/edit/write and governed hashline publication,
and task claim/settlement. Use actual disposable processes and databases; simulate
external providers only. A question was sent in this task; the subsequent goal
continuation was treated as permission to proceed at these listed interfaces.
Task 1 and the bounded Task 2 foundation have been implemented and reviewed
with the limited evidence below; the remaining interfaces and full-system
requirements have not passed verification.

## Task 1: Fix pause/resume falsely signalling cancellation

**Objective:** Only a true cancellation request may complete the cancellation future.

**Files:**
- Modify: `crates/hsm-agent-core/src/agent.rs`, `TurnCancellation::cancelled`.
- Create: `crates/hsm-agent-core/tests/cancellation.rs`.

**Observed defect:** `resume()` and `cancel()` notify one `event_listener::Event`.
`cancelled()` awaits one notification without rechecking its atomic flag.
The production driver selects this future and treats any completion as cancellation.

**Steps:**
1. Confirm the public test interfaces, then add a deterministic regression using `FutureExt::now_or_never` on a pinned cancellation future. Poll it pending, call `pause()` then `resume()`, and require it to remain pending. Call `cancel()` and require completion. No sleeps or private-field assertions.
2. Run the focused test and record its assertion failure on the original implementation. Use a bounded isolated-crate build if dependencies and disk permit; do not substitute a rewritten fixture for the real crate.
3. Replace the one-shot wait with:

```rust
pub async fn cancelled(&self) {
    loop {
        let notified = self.notify.listen();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}
```

4. Add a public `Agent` regression with an executor held at an explicit barrier: resume must not drop the executor or produce a cancelled result; explicit cancel must still win and join cleanup.
5. Run focused regressions plus existing cancellation precedence/queued cancellation/drain tests. Record exact commands, outputs, and build prerequisites.
6. Perform independent spec review, then code-quality review. Do not commit unrelated work.

### Task 1 execution evidence

- Implemented the loop above and three deterministic public-interface tests in
  `crates/hsm-agent-core/tests/cancellation.rs`. The tests own and manually poll
  the real driver through completion, using a provider response barrier.
- Removing only the loop reproduced two assertion failures: the cancellation
  waiter completed on resume, and the running Agent settled on resume. The
  explicit-cancel compatibility case passed on both versions.
- Restoring the loop passed **27 existing unit tests and 3 integration tests**;
  **1 pre-existing doctest was ignored**. Command:
  `RUSTC_WRAPPER= CARGO_BUILD_JOBS=1 cargo test --manifest-path /private/tmp/hsm-kernel-cancel.TJfFxI/Cargo.toml --offline --locked`.
- That isolated manifest targets the actual repository library and test files,
  pins direct dependencies to root-lockfile versions, and used a 99 MiB target.
  It does not establish root-workspace integration. Full root tests were not run.
- Owned-file rustfmt, diff whitespace check, and scoped drift guard passed.
  Shared-tree doctor reported 0 fatal conditions and 5 existing warnings.
- Independent spec review: PASS. Independent code-quality review: APPROVED.
  This fix does not establish external-resource cleanup or settle Tasks 2–6.

## Task 2: Preserve execution evidence through tools and transport

**Objective:** Unknown effects and unconfirmed cleanup survive every result transformation.

**Files:**
- Modify: `crates/hsm-agent-tools/src/lib.rs` (`ToolExecution`).
- Modify: `crates/hsm-agent-transport/src/executor.rs`.
- Test: `crates/hsm-agent-transport/tests/stack.rs`.
- Modify after overlap inspection: `src/tools/agent_tools_facade.rs`, `src/company_os/agent_transport_adapter.rs`, `src/company_os/code_mode_driver.rs`, `src/company_os/code_mode_receipts.rs`.
- Inspect and adapt actual producers in `src/company_os/mcp_transport.rs`, integration execution, coding workers, and `services/executor`.

**At inventory baseline:** `ToolExecution` had a success boolean, policy, and projection facts. `ToolAdmission` already had Execute/Replay/ReconciliationRequired and journal-completion failures already forced reconciliation. Code-mode receipts distinguish TransportFailed, but model/tool results lose that distinction.

**Steps:**
1. Inventory each actual producer and journal consumer; record applicable cleanup ownership and legacy serialized formats before choosing an additive versioned representation.
2. Add one public transport test where an external fake records an effect but returns unknown outcome. Assert a durable result and typed reconciliation-required completion, not a second model/tool dispatch.
3. Add typed execution certainty and separate cleanup evidence to the existing result contract; avoid redundant writable `success`/outcome authorities. Preserve legacy decoding without inventing effect or cleanup certainty.
4. Apply the reconciliation gate after durable completion and on exact replay, not before evidence is saved. Preserve policy/refusal reporting when persistence fails.
5. Add tests one slice at a time for fresh/replayed unknown outcomes, unconfirmed cleanup, known executed failures, policy refusals, and spill projection. Use the existing journal interface; do not mock internal policy logic.
6. Adapt each production facade/adapter without collapsing fields into text. Verify root adapter wiring with real compiled Company OS tests once build capacity is available.
7. Review spec compliance and then quality before declaring this requirement complete.

### Task 2 staged implementation boundary

The first slice implements the shared outcome/cleanup representation, honest
legacy decoding, and transport journal/replay/spill reconciliation behavior.
Compatibility reader changes in root/CLI files are mechanical only in that
slice. It does **not** complete producer migration or qualify root integration.

Explicit follow-on producers include the CLI MCP bridge (post-dispatch
timeout/EOF currently becomes an ordinary error), both registry facades,
registry output-schema failures after effects, code-mode remote and local
dispatch, worker cleanup, and the TypeScript executor evidence records.
Code-mode receipt failure must not replace the underlying refusal or unknown
external outcome with an ordinary retryable failure.

### Task 2 first-slice evidence

- Implemented `ToolOutcome`, derived `success()`, separate `CleanupStatus`,
  versioned serialization, honest legacy decoding, and a shared fresh/replay
  transport reconciliation gate after journal completion. Spill retains the
  full evidence. `Unspecified` cleanup explicitly proves no resource finality.
- Real behavior red/green: legacy receipt classification, unknown result
  continuation, successful result with unconfirmed cleanup, unresolved replay,
  and contradictory serialized success. Temporary disabling mutations restored.
- Already-built integration binaries passed **32 transport tests** (29 existing
  plus 3 joined-driver regressions) and **2 tool-evidence tests**. Their source
  semantics matched compilation; subsequent rustfmt-only changes were not
  recompiled. The tools/macro/policy and transport unit suites were not run.
- Full commands, binary/source hashes, and limits were written to the now-missing
  `/private/tmp/hsm-tool-evidence.Bp8VgC/evidence.md`; this is no longer durable
  evidence. The isolated workspace
  points at actual repository sources; its own transitive dependency resolution
  does not qualify root workspace features or dependencies.
- Compilation stopped with approximately 889 MiB free and a 264 MiB isolated
  target. Future builds must use a numeric free-space guard before invoking
  Cargo, not a print-then-build sequence. No deletion or root guard override.
- Scoped drift/whitespace and selected-file rustfmt checks passed; shared-tree
  doctor: 0 fatal, 5 existing warnings. Root/CLI checks, the JSON-encoding-failure
  regression, and expanded serde checks remain unrun. Independent spec review:
  PASS (source compliance); independent quality review: APPROVED for the bounded
  slice. Task 2 as a whole remains open.
- Quality follow-ups: the legacy test currently covers decode then encode,
  not a second typed decode; add full roundtrip/schema-rejection coverage and
  the JSON-error regression when compilation is safe again.
- This historical slice was **not safe mixed-version deployment evidence**:
  older boolean-only readers could ignore the new typed fields. The coordinated
  reader migration described below supersedes that implementation state, but
  rollout still requires current verification. No rollout occurred.

### Task 2 TypeScript continuation seam

The installed `services/executor` runtime loader provides a no-artifact test
path with `TSX_DISABLE_CACHE=1 node --import tsx --test src/execution-evidence.test.ts`
from that service directory. A numeric 128 MiB free-space check preceded the
baseline run: **15 tests passed**, no failures/skips, no dependencies downloaded.
Do not invoke `npm test` here while disk-constrained: its `pretest` invokes the
Linux sandbox build.

Additional source findings to address at actual producer boundaries:

- `recordToolCallWithEvidence` in `execution-boundary.ts` reduces a thrown
  external call to `false`, just like a known returned failure. Its catch also
  surrounds evidence finalization, risking a second finish attempt on a receipt
  failure. Preserve the original operation outcome separately.
- `runExecutionWithEvidence` aborts/deletes the evidence scope on thrown errors;
  verify preservation of prior effects rather than assuming an exception
  establishes that nothing happened.
- `code-mode-sessions.ts` receives boolean-only tool-result frames;
  `mcp-response.ts`, `types.ts`, and `mcp-run-evidence.ts` retain corresponding
  boolean records. End-to-end producer/consumer migration is still required.

### Task 2 consumer migration inventory and no-build baseline

- Independent source inspection found that `rlm_repl.rs`'s
  `ExecutorToolResult` and `coding_worker_runtime.rs`'s
  `VendorMcpToolEvidence` deserialize only tool/source/success. Extra typed
  fields would be silently discarded. RLM receipts/events reconstruct these
  narrowed records, and vendor ingestion credits outer `status == "success"`.
- `executor_bridge.rs` retains raw JSON but its success decision checks MCP
  `isError`, not nested certainty or cleanup. Preserve the existing integration
  settlement rule that mutating transport failures require reconciliation.
- `code_mode_transport.rs` separately validates per-cell execution identity
  and result counts; its termination acknowledgment has no cleanup evidence.
  Do not replace those existing identity checks during typed migration.
- Therefore the next production slice must migrate both producers and readers,
  retain typed fields in durable receipts/events, and gate successful completion
  on supported evidence semantics. Missing/legacy evidence is not confirmation.
  A TypeScript-only additive field is not an end-to-end implementation, and no
  mixed-version rollout is qualified.
- In this continuation, under a numeric 128 MiB free-space guard, the installed
  no-cache Node loader passed **38 tests** across `execution-evidence`,
  `execution-boundary`, `mcp-http`, `mcp-response`, and `mcp-run-evidence`.
  `node node_modules/typescript/bin/tsc --noEmit --incremental false` also passed
  from `services/executor`. These are unchanged-production baseline checks,
  not new uncertainty regressions or root Rust integration evidence. No build,
  dependency download, or production call was made.

### Task 2 TypeScript producer implementation evidence

The resumed production slice now preserves typed run/tool evidence through
the execution interface, MCP structured output, and vendor v2 records. Worker
exceptions retain prior effects, pending calls become unknown, and late
completion cannot overwrite sealed uncertainty. External-call exceptions keep
their original identity even when receipt finalization fails. A trusted,
single-assignment cleanup callback is separate from backend-returned fields.
Governed success requires explicit cleanup finality for both run and tools.

Strict enum parsing, contradictory/legacy evidence, shadowed/nested MCP
declarations, and exact-cap HTTP response overflow have real red/green
regressions. Boolean-only code-mode receipts are retained but cannot authorize
continuation. This deliberately requires Rust protocol migration; it is not
a claim that the existing mixed-version code-mode path remains usable.

Implementer verification in this resumed session:

- `TSX_DISABLE_CACHE=1 node --import tsx --test src/execution-evidence.test.ts src/execution-boundary.test.ts src/mcp-http.test.ts src/mcp-response.test.ts src/mcp-run-evidence.test.ts`
  from `services/executor`: **60 passed**, zero failures/skips.
- `TSX_DISABLE_CACHE=1 node --import tsx --test src/code-mode-sessions.test.ts`:
  **12 passed** using real macOS sandbox processes with approved execution
  outside the restrictive command sandbox. No build or download was invoked.
- `node node_modules/typescript/bin/tsc --noEmit --incremental false`: passed.
- Owned whitespace and newline-scoped drift checks passed; shared-tree doctor:
  0 fatal, 5 existing warnings. Last reported free space: 378,163,200 bytes.

Those counts describe the intermediate producer slice. Subsequent independent
reviews caught and corrected nested failure contradictions, uncertainty lost
through history eviction, waiting without cleanup finality, and contradictory
waiting granting resume. Active executions now reserve bounded uncertainty
capacity before dispatch; unresolved records cannot be evicted to admit work.
Capacity exhaustion fails closed, without an unbounded tombstone collection or
any claim of restart durability.

The final producer population passed **82 tests**. Its independent spec and
code-quality rechecks both passed. The actual sandbox owner additionally records
cleanup only after child/owned-stream closure and successful temporary removal,
preserves original errors on combined cleanup failure, and latches the first
timeout/terminal stop cause. Sandbox spec and quality reviews both passed.

The main agent's final combined execution on the reviewed files passed
**104 tests, 0 failed, 2 Linux-only tests skipped on macOS**:

```sh
# From services/executor; uses installed tooling, no sandbox build hook.
TSX_DISABLE_CACHE=1 node --import tsx --test src/execution-evidence.test.ts src/execution-boundary.test.ts src/mcp-http.test.ts src/mcp-response.test.ts src/mcp-run-evidence.test.ts src/code-mode-sessions.test.ts src/sandbox.test.ts
```

Full output was written to the now-missing
`/private/tmp/hsm-executor-reviewed.EF8X77`; the count is not durable evidence.
Executor no-emit TypeScript verification passed on the final producer changes.
The real macOS child tests required approved execution outside the restrictive
command sandbox; no build, download, database, or production request occurred.
Missing-close deadline expiry was not directly runtime-induced, and Linux
execution is not qualified by macOS passes or skipped fixtures. Rust readers,
durable settlement/claim fencing, full cleanup guarantees, and database
durability remain unqualified. No rollout or database cutover occurred.

### Task 2 coordinated reader correction (2026-09-09)

The Rust authority readers now deserialize exact
`hsm.executor_execution_evidence.v2` records, retain typed outcome/cleanup data
in RLM and vendor receipts, and stop continuation when any run or nested tool
requires reconciliation. Successful facade constructors explicitly use
`cleanup: not_required`; every non-final cleanup state, including the prior
default `unspecified`, fails closed. Code-mode producer and consumer frames now
require exact `hsm.code_mode_tool_result.v2` evidence; legacy or unsupported
frames are protocol failures rather than boolean success authorization. This is
an atomic source migration boundary, not evidence that older deployed processes
were upgraded or safely interoperated.

Current no-build verification passed the **30-test reporter suite**, the
**34-test focused executor evidence/MCP suite**, the **16-test real code-mode
sandbox suite**, and executor TypeScript `tsc --noEmit --incremental false`.
The three test logs are persisted in the durable artifacts above. Targeted
Rust `rustfmt --check` also passed. Rust compile/tests were not run because the
existing 24 GiB build guard was not satisfied; these source changes therefore
remain unqualified by Rust type checking or execution.

## Task 3: Make cleanup bounded and observable

### Root integration constraints confirmed during the resumed pass

- A parser-only Rust migration is insufficient: after an executor `error`,
  `execute_rlm_step_loop` can continue another model/tool step. Typed uncertainty
  must stop that loop after its receipt is retained, not merely change a label.
- `settle_rlm_worker_run` currently normalizes unsupported statuses to `error`
  and releases checkout for non-waiting outcomes. Adding a new string to an
  adapter cannot by itself preserve task/claim authority during reconciliation.
  The durable settlement path must participate and be verified together.
- Company OS `RunStatus::Waiting` is a terminal operator handoff, whereas the
  executor's `phase: waiting` means nonterminal interaction. Do not map these
  spellings directly or reuse `settlement_pending` (external task-close debt)
  for unresolved tool effects. Existing lifecycle semantics remain authoritative.
- Vendor evidence must retain uncertainty even when a worker emitted assistant
  text: that text is currently an alternative success predicate for vendor
  analysis runs, not proof that a preceding uncertain tool completed safely.
- Executor interaction resume reruns saved source through `executeCode`.
  Confirmed local cleanup is only a resume prerequisite, not evidence that
  replaying earlier completed external calls is safe. Durable receipt replay,
  idempotency, and claim/budget authority still require joined verification.

These are inspected source constraints, not executed root regression evidence.

**Objective:** Cancellation can complete without pretending resources were reaped or external effects reversed.

**Files:**
- Inspect/modify: `crates/hsm-agent-core/src/agent.rs`, `crates/hsm-agent-runtime/src/` completion owners.
- Modify: `src/harness/owned_process.rs`, `src/company_os/coding_worker_runtime.rs`.
- Test existing public worker execution interface and `crates/hsm-agent-runtime/tests/conformance.rs`.

**Observed gaps:** The core drain discards the executor result and emits Cancelled whether drain completes or times out. Worker cleanup includes a second unbounded child wait and an unbounded stderr task join. Process-group guards do not constrain a descendant that escapes the group; do not claim universal process confinement.

The worker's `process_cleanup_confirmed` check currently gates the optional
asupersync region path, not every runtime path. Also,
`cancelled_runtime_outcome` reduces any `AgentError` to an ordinary error run
while retaining tool-call count. Adding a typed core reconciliation error alone
therefore will not qualify Company OS settlement; the worker/root projection
must preserve it too. These are source findings, not executed failure probes.

**Steps:**
1. Reproduce cancellation during tool completion using explicit start/effect/cleanup barriers.
2. Preserve cancellation intent separately from effect verdict and cleanup completion using Task 2's contract; no duplicate completion authority.
3. Bound child waits and stream/task joins. Ensure spawned observers are joined or aborted-and-joined; an outer future drop is not proof of cleanup.
4. Test noncooperative children, inherited pipes, cleanup timeout, natural completion racing cancel, and process-group escape within declared OS support. Use real disposable subprocesses, not production workers.
5. Inspect claim/reservation release callers; do not release authority on local cancellation alone when effects or cleanup are uncertain.
6. Verify receipt and reconciliation behavior at the real Company OS interface and review both spec and quality.

## Task 4: Enforce document revisions at mutation

**Objective:** One snapshot produces both content and receipt, and guarded writes cannot ignore an explicit revision.

**Files:**
- Modify: `src/tools/file_tools.rs`, `src/company_os/pre_write_guardrails.rs`, `src/company_os/workspace_hashline.rs`.
- Inspect/modify as needed: `src/company_os/rlm_tools_bridge.rs`, `src/company_os/agent_file_leases.rs`.
- Inspect dirty overlap before any change: `src/tools/registry.rs`.
- Reuse: `crates/hsm-hashline/src/snapshot.rs`, `crates/hsm-hashline/src/edit.rs`, `crates/hsm-hashline/tests/protocol.rs`.

**Observed defects:** ReadTool reads content then reopens for the digest. WriteTool/EditTool advertise but ignore `expected_file_digest`. Registry freshness preflight precedes an awaited checkpoint. Optional guardrails may skip supplied digests. Governed new-file publication uses overwrite-capable persistence.

**Steps:**
1. Add a public read test asserting displayed content and receipt come from the same captured bytes, including truncated reads and the SRT path. Avoid a timing-only flaky race; use an explicit external filesystem seam/barrier when needed.
2. Read a bounded byte snapshot once and derive content and digest from it. Never reopen merely to stamp the receipt.
3. Add stale explicit-revision write/edit tests with and without an active gateway/required-receipt policy. Refuse before any mutation, including receipt evidence at task-anchored routes.
4. Make caller-supplied revision validation unconditional and enforce it at actual publication, not only registry preflight.
5. Integrate a common cross-process cooperative per-file guard covering read/validate/construct/publish across participating native and governed writers. An in-process mutex or atomic rename alone is insufficient.
6. Use no-clobber creation; test two creators and two writers starting from one revision. Preserve existing symlink/path/lease guards.
7. Declare raw shell/vendor builtin file writes outside the cooperative guarantee unless execution authority actually confines them. Do not market cooperative locking as protection against arbitrary filesystem writers.
8. Run existing stale-snapshot, successor-lease, shared-lease, expiry, symlink, and refusal-receipt cases plus new public-tool cases. Review spec and quality.

## Task 5: Assemble truthful joined-system evidence

**Objective:** One repeatable command runs the real failure cases and retains attributable outcomes.

**Files:**
- Create: `scripts/company-os-execution-contracts.mjs` and CLI behavioral tests.
- Modify: `scripts/adapter-lifecycle-conformance.mjs` and its generated source-only report to separate source wiring from behavioral proof.
- Reuse: `scripts/company-os-ledger-role-adversarial.sh`, `scripts/company-os-backup-restore-test.sh`, existing Rust task claim/budget/terminal tests.
- Document: `docs/company-os/EXECUTION_CONTRACTS.md`.

**Steps:**
1. Inventory current executable tests for each required scenario; map every report claim to a specific behavioral test and current source revision.
2. Design a CLI runner with explicit disposable database selection and no default production credentials. Record commands, source hashes, exit status, test counts, failures, skips, and resource blocks.
3. Add CLI tests proving child failure, zero selected tests, skipped required tests, missing prerequisites, and stale/mismatched evidence cannot yield an overall pass.
4. Run kernel/adapter/process/document cases, then actual concurrent claims, budget admission, exact terminal retry, stale-generation settlement, crash reconciliation, and full-schema restore/permissions against isolated fixtures.
5. Do not promote grep checks or synthetic SQL primitives into application-level proof. Preserve each population and its limitations.
6. Integrate with the canonical release path only after behavior and failure semantics are reviewed; don't silently change unrelated in-flight release scripts.

### Task 5 prerequisite inventory (read-only; not executed)

- `company-os-backup-restore-test.sh` provisions representative tables, a
  function, a view, canonical roles, memberships, and sentinel receipts. Its
  own PASS boundary is representative objects and ACLs, **not all migrations**.
- `company-os-ledger-role-adversarial.sh` exercises the real migrator and
  restored four-pool HTTP runtime. By default it can build an old checkout and
  run Cargo for the current console. A bounded evidence runner must require
  attributable, prebuilt old/current migrator and console binaries or report
  build-capacity blocking; it must not accidentally bypass the root build guard.
  Existing override seams are `HSM_LEDGER_ROLE_OLD_MIGRATOR`,
  `HSM_LEDGER_ROLE_OLD_CONSOLE`, `HSM_LEDGER_ROLE_MIGRATOR`, and
  `HSM_LEDGER_ROLE_CONSOLE`.
- Candidate actual database regressions include auto-dispatch claim/receipt
  rollback, stale-generation cancellation, hard-stop budget database failure,
  atomic exact-run terminal settlement, and terminal-link reopen races. These
  live in the root test harness; finding their source is not execution evidence.
- At inventory, the lifecycle generator labeled four adapters
  `integration_proven` and the browser `unit_proven` while executing only
  source-text checks. Both classes of status were corrected in the slice below;
  no runtime tests run in that script.

### Task 5 source-label slice (2026-09-08)

- Corrected the generator and generated artifact to
  `hsm.adapter_lifecycle_source_check.v1`, `source_only`, and zero behavioral
  tests. Each adapter lists only source patterns actually checked.
- Moved this artifact out of parity behavioral `proof_refs` into
  `source_check_refs`. The parity audit validates their existence and rejects
  source-only/legacy lifecycle JSON in behavioral refs even when renamed.
  Independent capability statuses and test references are preserved; the audit
  now explicitly reports structural ledger validation, not runtime proof.
- Four behavioral reporter regressions showed real red/green; two preservation
  cases cover stale-artifact read-only rejection and source-pattern failure.
  `node --test scripts/adapter-lifecycle-conformance.test.mjs scripts/hermes-hsm-parity-audit.test.mjs`:
  **6 passed**. Generator `--check`, parity audit, scoped drift, and whitespace
  checks passed. Shared-tree doctor: 0 fatal, 5 existing warnings.
- Independent spec review: PASS. Code-quality review: APPROVED. These are tests
  of the evidence-reporting CLI, not execution/settlement/recovery tests.
- Minor review follow-up remains: test legacy schema-only and legacy
  `proof_level`-only rejection separately. Current source handles both, but the
  renamed-artifact test exercises the new report. A follow-up dispatch hit the
  agent-thread limit; no additional test coverage is claimed.

### Task 5 executable runner review boundary

The initial runner slice reported **17 passing Node reporter tests** and a
canonical run with **21 blocked entries, zero executed and zero passed**. Its
catalog retains 14 exact Rust selections and seven required coverage gaps;
fixture reports cannot qualify Company OS. No domain tests were launched.

Independent spec review requested changes before approval:

1. Source inventory omitted actual compiled inputs such as configuration JSON
   and embedded web TypeScript, so its common-revision claim was incomplete.
2. Normal child completion could leave same-group descendants running with
   ignored stdio; only timeout/interruption triggered process-group cleanup.

Both findings were fixed with real red/green regressions. Re-review also
caught gitlinks, symlinks and nested repositories being treated as ordinary
files. The new `input-inventory.mjs` binds file contents, admitted symlink
targets, gitlink index/HEAD/dirty and untracked contents, and nested repositories;
separate `.codex-worktrees/` checkouts are explicitly outside authority.
The implementer reported **25/25 reporter tests passed**, scoped drift and
whitespace checks passed, and shared-tree doctor: 0 fatal, 5 existing warnings.
Independent spec re-review passed for this bounded runner slice.

Quality review requested three corrections: attribute the toolchain using the
wrapper's actual cwd/PATH; hash `__proto__` filenames as data; and redact
sequence-fixture reports. All three now have real red/green regressions and
are fixed. The final reporter suite passed **28/28 tests, zero skipped**;
scoped drift and whitespace checks passed, and shared-tree doctor reported
0 fatal conditions and 5 existing warnings. Final independent spec recheck:
**PASS**. Independent quality re-review: **APPROVED** for this bounded runner.
Reporter correctness does not complete joined execution, settlement, recovery,
or performance evidence. No Rust compilation or database execution is claimed.

Production continuation targeted `services/executor`: retain unknown
external outcomes and prior effect evidence across exceptions, refuse continued
tool dispatch/successful terminal after uncertainty, and carry typed evidence
through executor/MCP/vendor result interfaces. The coordinated Rust
authority-reader and exact code-mode schema migration described below now
implements the corresponding fail-closed boundary; no mixed-version rollout
or root Rust build qualification is claimed.

## Task 6: Measure and improve streaming paths

**Objective:** Establish a reproducible baseline, then fix measured hot paths without speculative rewrite.

**Files:**
- Inspect: `crates/hsm-agent-core/src/events.rs`, `crates/hsm-agent-transport/src/executor.rs`, `src/company_os/run_story.rs` and its consumers.
- Inspect overlapping active work: `web/company-console/app/lib/agent-chat-stream-limits.ts` and related stream runtime files.
- Add measurements to the execution-contract evidence runner or existing benchmark harness, not a second release authority.

**Steps:**
1. Run fixed small/large streamed fixtures through actual provider parsing/event projection and record elapsed time, bytes/events, queue saturation, and retained-memory measurements with toolchain/host/input hashes.
2. Establish a slow-consumer case and observe existing backpressure; verify no dropped terminal evidence.
3. Change only measured repeated work or unbounded retention, preserving event ordering and cancellation. Add behavioral regressions before the fix, then rerun the identical benchmark inputs.
4. Report before/after and losing cases; noisy host timing is evidence, not an unreviewed hard release gate.

### Task 6 bounded Console streaming evidence

Implemented `scripts/execution-contracts/streaming-baseline.mjs` against the
actual exported Console `streamAgentChat`, with only the external provider
replaced by a bounded pull-based fixture. The production correction narrows
the catch to JSON parsing: consumer errors stop delivery and keep their exact
identity. The reader is released after cancellation/EOF; cancellation failure
does not replace the consumer error. The other session's response and line
buffer limits are preserved.

Four new public-interface tests reproduced **3 failures and 1 pass** before
the correction. Afterward, **26 related Console checks passed**, with no
failures/skips; Console `tsc --noEmit --incremental false` passed. Independent
spec review: **PASS**. Independent quality review: **APPROVED**. Scoped drift
and whitespace passed; shared-tree doctor: 0 fatal, 5 existing warnings.

Run from `web/company-console`:

```sh
node --disable-warning=ExperimentalWarning --experimental-strip-types --import ./scripts/register-tsconfig-paths.mjs --test scripts/agent-chat-stream-llm.test.mjs scripts/agent-chat-stream-limits.test.mjs scripts/agent-chat-provider.test.mjs scripts/agent-chat-stream-shaping.test.mjs scripts/agent-chat-client-stream.test.mjs
node node_modules/typescript/bin/tsc --noEmit --incremental false -p tsconfig.json
node --disable-warning=ExperimentalWarning --expose-gc --experimental-strip-types --import ./scripts/register-tsconfig-paths.mjs ../../scripts/execution-contracts/streaming-baseline.mjs --phase after
```

Before and after artifacts were written to the now-missing
`/private/tmp/hsm-stream-before.Huf2gA` and
`/private/tmp/hsm-stream-after.HFCfal`; neither is durable evidence. Both reported fixture SHA-256
`797c288a1ebdc97605a7b4b5ed1743fae2363199b7b304afd95f665efa6ffff2`, and each
selected source snapshot is coherent. The before run correctly exits with
failed reader-release observations; the after run passes those scoped checks.

| Fixture | Events | Wire bytes | Before ms | After ms | Maximum fixture backlog |
|---|---:|---:|---:|---:|---:|
| Small | 128 | 14,080 | 19.70 | 18.02 | 2 |
| Large | 4,096 | 450,560 | 25.55 | 24.20 | 2 |
| Slow writer | 256 | 28,160 | 298.74 | 305.37 | 2 |

Order, counts, and full text match in both runs. Reports also retain sampled
RSS/heap, post-GC deltas, and scoped source/fixture/host hashes. These fixed-order
single samples include instrumentation/runtime effects and show mixed timings:
**no speedup, leak-freedom, or long-run memory guarantee is claimed**. Real
socket/provider/UI queues, Rust EventSink ordering/retention, terminal durability,
and full dependency provenance remain outside this measurement. The catalog's
full streaming gap stays open; this script is not a release gate.

## Handoff and final audit

### No-build streaming probe and resolved loader prerequisite

The resumed pass attempted to import the actual Console `streamAgentChat`
interface through the installed executor TS loader, with network calls disabled.
The first import failed with `ERR_MODULE_NOT_FOUND: server-only` from
`company-os-server-auth.ts` before a streamed fixture or provider request ran.
The secret-free papercut was written to the now-missing
`/private/tmp/hsm-execution-papercut.SDzc2L/papercuts.md`; the default papercut
directory was outside the writable sandbox, so the existing recorder used a
task-specific temporary directory.

The existing Console `scripts/register-tsconfig-paths.mjs` subsequently resolved
that prerequisite without installation. Actual `streamAgentChat` then ran under
Node v22.16.0 on macOS with synthetic pull-based provider streams and the real
awaitable writer interface. Exploratory small/large/slow cases delivered
128/4096/256 ordered deltas and 8192/262144/16384 response characters, with
maximum fixture backlog 2. Observed elapsed times were approximately
19.7/18.6/337.2 ms; cold startup, warm JIT, explicit slow-writer delay, and harness
memory make these **not comparable optimization results**. This probe did not
bind a full source inventory or qualify Rust event queues, sockets, terminal
durability, or long-run memory bounds.

Two concrete observations are carried into the production follow-up: the reader
lock remained held after completion, and a rejecting writer's exact error was
swallowed (two attempted writes, successful return `ab`). No provider request,
dependency installation, or production state mutation occurred. A reproducible
scoped baseline and public-interface regression/fix subsequently completed the
bounded review above; the full streaming requirement remains open.

Scoped drift checks require **newline-separated** paths in
`AGENT_RED_SQUIGGLES_CHANGED_FILES`, as read by the script's `while read` loop.
A comma-separated value is not an equivalent scoped file population.

### Disk-constrained continuation

The user corrected the blanket 24 GiB prerequisite and requested continued
implementation. That threshold belongs to the existing full Rust test build,
not source editing or no-build Node tests. The earlier blanket 128 MiB cutoff
for tiny no-build work was also unnecessarily restrictive. For the resumed
runner-fix pass, allow at most 5 MiB of new source/temporary fixture data while
checking a numeric 64 MiB free-space reserve before edits and tests. Do not
compile, download, run databases, delete user data, or change the root build
guard. Reassess actual resource needs separately before larger work; do not
report that all implementation requires 24 GiB or that this reserve proves a
large build will fit.

After actual `ENOSPC` failures in both editing paths, the user explicitly
approved removing only `/private/tmp/hsm-kernel-cancel.TJfFxI/target`.
The exact non-symlink temporary directory was validated and its 270,504 KiB
of rebuildable compiled outputs removed. Free space then measured 403,028 KiB.
The isolated manifests and `/private/tmp/hsm-tool-evidence.Bp8VgC/evidence.md`
were later found missing. Earlier compiled test results are historical narrative; their
deleted binaries cannot now be rerun without rebuilding. This approval does
not authorize further cache or user-data deletion.

The cancellation fix, bounded typed-result foundation, source-proof labeling,
evidence reporter, coordinated Rust reader/code-mode source migration,
per-target revision publication lock, TypeScript executor/local sandbox slices,
and scoped Console streaming correction have completed their bounded reviews.
The full five-part goal remains unfinished. With less than 1 GiB available, do
not compile or download more dependencies. These completed no-build slices do
not qualify root-wide producer coverage, durable settlement/claim fencing,
database-backed revision and recovery behavior, or Rust streaming/long-run
memory work. Root verification requires a build-capable environment satisfying
the existing test guard; it is not a prerequisite for all source edits or
no-build checks. No further cleanup of user data is authorized by this plan.

- Keep this plan's full requirements open until each has actual implementation and proportionate verification.
- Run scoped `bash scripts/agent-red-squigglies.sh` and `node scripts/shared-tree-doctor.mjs --attribute` after edits.
- Root code needs `bash scripts/cargo-reliable.sh check --lib` and `bash scripts/cargo-reliable.sh test --lib` with adequate disk; crate-only proofs do not replace root wiring tests.
- Independently review the integrated diff for spec compliance, then quality/security. Preserve unrelated edits; no broad staging or commits.
- Final report names remaining blockers and unrun checks. No production changes or authority cutover are authorized by this plan.
