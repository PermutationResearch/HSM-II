# World → Beads → bv → verified repair implementation plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.
> Execution is a separate task. Work sequentially by default, follow the execution session's instructions on delegation, and retain integration ownership. This document does not authorize deployment, automated human decisions, or changes to production company policy.

**Goal:** Every eligible living-world failure becomes durable, deduplicated Beads work; `bv` helps prioritize it; Company OS admits a repair agent; a human accepts the exact candidate; deterministic verification and canonical execution receipts authorize Beads completion; OptChat retains the resulting lineage.

**Architecture:** Postgres owns world events, repair coordination, authorization, and verification evidence. A company-bound executor publishes repair work into its existing Beads ledger through governed commands, while the existing Beads/Flywheel projection and claim/close outbox remain the planning and execution boundaries. Pi Durable is an execution adapter and OptChat a recoverable memory projection; neither independently creates repair turns or grants completion authority.

**Tech stack:** Rust/Axum/sqlx/PostgreSQL; `company-os-world` Lisp evaluator; Node scripts; Beads `br` and `bv`; Pi Durable/SQLite/Cloudflare local workerd; Company Console and Zeron.

**Status:** Proposed implementation, researched 2026-10-10. No feature implementation, Beads mutation, commit, deployment, or acceptance run is performed by writing this plan.
**Status:** Backend implementation and PostgreSQL acceptance passed on 2026-10-10 (6 repair tests, 24 existing HTTP tests, fault probes and claim recovery proof). Console browser acceptance passed. Full native build and isolated native UI smoke passed (synthetic API, no production review). Unattended Pi wake authorization and production enrollment/deployment remain pending.

---

## 1. Completion contract

```mermaid
flowchart TD
    F[Authoritative world failure] --> I[Durable intake and eligibility]
    I --> B[One repair episode linked to a Bead]
    B --> V[bv readiness and priority evidence]
    V --> A[Company OS claim and fresh run admission]
    A --> P[Agent proposes checked repair]
    P --> H[Human accepts exact definition version]
    H --> T[Isolated deterministic verification]
    T --> R[Canonical successful completion receipt]
    R --> C[Existing governed Beads close outbox]
    C --> D[Readback confirms external close]
    D --> O[Task terminal settlement and outcome lineage]
    O --> M[OptChat projection and future retrieval]
    M --> A
```

Completion means all of the following are demonstrated through supported public boundaries:

1. A real world call failure produces exactly one intake record, even after crash/restart and overlapping workers.
2. An eligible incident eventually has one canonical Bead and one correlated repair task; an ineligible incident has a recorded disposition and creates no inference work.
3. A burst larger than the event endpoint's page size loses no committed events.
4. `bv` sees the repair in the company-bound graph; Company OS recommends and claims it only when dependencies, assignment, policy, capacity, and budgets allow.
5. A builder can inspect and propose, but cannot accept its own candidate, grant itself write permissions, or close the repair by reporting successful text.
6. Human acceptance names the exact version and preserves existing independent-review requirements.
7. Verification proves the original regression and dependent examples against pinned source, inputs, state, clock, and expectations; verification causes no live world writes.
8. Only matching fresh verification and canonical successful run/completion evidence make the bead closeable. Actual external close and readback precede task terminal settlement.
9. Rejected, stale, superseded, ambiguous, cancelled, and exhausted repairs remain explicitly unresolved or have a reviewed non-success disposition.
10. An authorized person can navigate failure → episode → bead → task → builder run → candidate → acceptance → verification → completion → external close receipt.

This is an application-repair loop. It does not automatically edit Company OS platform source, activate agent self-updates, send external email/payments, or promote skills/policy. Those retain their own existing review and effect paths.

## 2. Observed baseline and integration prerequisite

Two source trees were inspected. Do not begin implementation by copying patches into the shared dirty checkout.

| Source                                                                 | Observed revision                          | Relevant state                                                                                                          |
| ---------------------------------------------------------------------- | ------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| Current shared checkout                                                | `eb43fa3d2e5df2720946eb7129d5f474ab37e3cb` | Normal-machine durable runtime, Beads/Flywheel bridge, JSON application kernel; living-world and DO package absent here |
| Integration checkout at `/private/tmp/hsm-market-integration-20261008` | `3ddab5ec5abba36537eff37d4a554d07cb2d42c8` | Actual Lisp living world, Pi Durable DO adapter, native world controls, world-event memory projection                   |

Revisions and paths are observations, not a durable branch-selection policy. At execution, resolve the current integration branch/ref, preserve shared edits, create/reuse a managed isolated worktree, and record the actual base SHA. Verify that it includes BOTH the living-world integration and the newest canonical Beads finalizers/outbox behavior before extending either.

### Existing seams to reuse

| Concern                                    | Existing files                                                                                                            | What is missing for this loop                                                                         |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| Lisp definitions, examples, buffered calls | `crates/company-os-world/src/world.rs`, `src/company_os/world_http.rs`                                                    | Pinned failure reproduction, validated repair association, accepted-repair verification               |
| World events                               | `migrations/20261008010000__living_world.sql`                                                                             | Transactional delivery/intake, lossless projection API, retained failure context                      |
| Beads mutation guard                       | `scripts/br-governed.mjs`                                                                                                 | Recoverable create/ensure operation keyed by external reference                                       |
| Claim/close and receipts                   | `src/company_os/bead_outbox.rs`, `src/company_os/bead_correlation.rs`, `src/company_os/task_terminal_settlement.rs`       | Explicit world-repair closure predicate and acceptance/verification handoff                           |
| Projection and ranking                     | `scripts/sync-br-bv-company-os.mjs`, `src/company_os/flywheel_selector.rs`                                                | Exact repair task reuse, repair capabilities/policy, world gate evidence                              |
| Native/auto/external finalizers            | `src/company_os/http_worker.rs`, `src/company_os/http_ops.rs`, `src/company_os/external_adapter.rs`                       | Builder success must not stamp repair completion before acceptance and verification                   |
| Outbox executor                            | `scripts/company-os-beads-outbox-worker.mjs`                                                                              | Creation and verification-gate publication through a typed, company-bound boundary                    |
| Verification gate script                   | `scripts/beads-verification-gates.mjs`                                                                                    | Currently invokes raw `br gate report`; move mutation to governed wrapper and exact target transition |
| Pi steward                                 | `services/companyos-pi-durable/src/agent.ts`                                                                              | Replace direct repair-turn queue with observation/projection of backend-coordinated work              |
| OptChat                                    | DO `src/optchat/memory.ts`; local `services/companyos-durable/world.mjs`                                                  | Repair lifecycle events, durable paginated catch-up, authoritative link retrieval                     |
| Product surfaces                           | Console `app/workspace/world/page.tsx`, `app/lib/living-world.ts`; desktop `crates/ui/src/company/world.rs` and `bots.rs` | Repair status and evidence chain, Beads link, reviewed disposition                                    |

The latest preserved review reports 104 Pi tests and 24 HTTP/PG tests passing; these are historical reports, not checks run for this plan. Earlier integration docs are stale about what is built. Cloud deployment, live desktop-to-Worker inference, and live provider cache savings remain unverified.

### Context to read during implementation

- Root and nearest `AGENTS.md`; `docs/company-os/world-model-and-intelligence.md`; `intelligence-layer-dri-alignment.md`.
- `docs/company-os/LIVING_WORLD.md`, `ZERON_PI_DURABLE_BOTS.md`, `OPTCHAT_CACHE.md`, `PLUGIN_RING.md` from the selected integration base.
- `docs/company-os/trace-to-skill-promotion-contract.md`, `eval-pack-and-scoring-contract.md` only for optional later skill learning; do not route Lisp acceptance through skill promotion.
- `docs/LOCAL_CHECKS_AND_CI.md`; `scripts/shared-tree-doctor.mjs`; `scripts/agent-red-squigglies.sh`.

## 3. Decisions fixed by this plan

### 3.1 Authorities and company binding

- World source, state, acceptance, and errors: existing company-scoped Postgres world ledgers.
- Repair episode: new Postgres coordination stream/projection, referencing existing task/run/evidence ledgers instead of replacing them.
- Engineering work status/dependencies: the explicitly bound company's Beads ledger.
- Execution: canonical Company OS admission and task/run finalizers.
- Priority: `bv` recommendations plus existing Flywheel ranking, always advisory.
- Memory: OptChat projection, never acceptance or completion authority.

The current `.env.br-bv.local` binds one company to one ledger. Enrollment must validate that exact company/workspace/ledger binding. Never project another company's private data into the engineering repo's `.beads`, and do not silently initialize customer Beads ledgers. Companies without enrollment show `beads_not_enrolled`; incidents remain durable for later enrollment.

Separate enrollment permissions: observation/intake, Beads publishing, and unattended repair execution. Ingesting a failure does not authorize inference. Only an explicit human policy decision may enable unattended world repairs or the `company-os-auto` label. Read repair metadata through company permissions; retrieve sensitive failure artifacts through existing artifact permissions.

### 3.2 Failure eligibility and storm control

All authoritative `call_failed` events receive a durable intake disposition. Initially support named accepted definitions; expression failures are recorded for triage, not automatically treated as definition repairs.

Automatically propose work only for reproducible runtime defects under an enrolled policy. Record expected validation errors, authorization denials, missing private context, stale references, user-input mistakes, and resource-limit events needing human triage without blindly modifying code. HTTP refusals that never produced a world event are outside this producer; observe them through the existing tool/trace failure system.

Unknown classification becomes `needs_triage`, never success. An agent may suggest classification, but deterministic policy and an attributable human override decide execution eligibility. A caller's expected-error intent must be explicit; do not infer it solely from error wording.

Use two identities:

1. Exact delivery: unique `(company_id, source_event_id)`; every event is accounted for once.
2. Active episode: unique open episode for `(company_id, definition_name, failed_version_id, failure_fingerprint)`.

Fingerprint structured error kind/definition stack plus canonical failing args and reproduction identity. Do not hash free-form messages alone. Aggregate genuinely identical recurring incidents, retaining each source event ID and occurrence count. Changed inputs are separate until a reviewer deliberately groups them. After a closed repair, a new occurrence starts a new generation rather than rewriting the original episode or success.

Default limits for the first rollout: one repair builder per company; at most three builder attempts per episode; 20 newly published repair beads per company/hour; bounded intake batches of 100; exponential transport retry from 2 seconds to 5 minutes with jitter. Overflow remains durable `rate_limited` work, with visible queue age. These are proposed operator defaults, not observed configuration. Human review wait is not a builder attempt and burns no continuing inference grant.

Tag diagnostic/verification calls with a server-authenticated repair context and mark their failures as evidence for that episode. Do not suppress every failure from the same agent: ordinary agent calls can reveal real defects. This replaces the steward's current own-actor heuristic.

### 3.3 Reproduction and expectations

A failure record must reference retrievable exact arguments, the accepted definition/dependency versions, error structure, host-supplied `now_ms`, and the required state snapshot/digest. Large args are currently omitted from public events; retain them in the tenant artifact store before the failing call transaction commits, with privacy-controlled retrieval. Keep write history out of model memory and Beads descriptions.

Capture full bounded state for state-dependent reproduction, or a rigorously complete evaluator-read set; v1 uses the existing bounded world-state snapshot for correctness. Pin snapshot bytes, do not merely store a hash. Apply existing retention limits, and label expired/unavailable evidence `context_unavailable`. No automatic repair can claim reproduction from today's mutable state.

The model may propose a new expected result, but it cannot define correctness by itself. A repair candidate includes the original failing args/state/clock as a regression example. Human acceptance approves both source and example expectations. Verification proves the old version fails that approved regression and the candidate passes it, plus all existing dependent examples. Merely changing the original failure to `expect_error` is not a successful repair unless a human explicitly classifies the incident as an intended rejection; that closes as a distinct reviewed disposition, not a repaired outcome.

### 3.4 Durable delivery and Beads creation

Create world-event delivery rows in the SAME transaction as the source event. Enumerate pending rows with row locking/leases; do not depend on polling the latest 50 events, UUID order, or `created_at > last_seen`. Concurrent transactions can commit out of timestamp/sequence order.

For memory feeds, use a bounded company-serialized projection sequence assigned under a projection lock held through transaction commit. An opt-in repair-enabled company acquires this lock before world locks, and all event-producing paths follow the same order. This prevents cursor gaps caused by late commits; it adds short write-path serialization that must be measured. Legacy memory backfill has its own high-water snapshot and immutable mapping, followed by live catch-up. The critical repair inbox itself remains per-event pending rows, independent of that projection cursor.

Do not call `br` or a network service inside a world SQL transaction. The producer only writes delivery/context metadata; the executor performs external work later. If required metadata cannot be retained, record the failure with `context_unavailable`; if the durable intake transaction fails, fail visibly rather than claim that a committed failure is covered by the repair loop.

External reference example: `companyos-world-repair:<company UUID>:<episode UUID>`. `br create --help` supports `--external-ref`, but has no caller-supplied ID/idempotency option. Therefore implement a governed `ensure` adapter:

- Hold the existing ledger mutation lock across exact external-ref lookup, optional create, and readback.
- Use the ordinary governed mutation invariants and export/merge-anchor refresh; do not invoke the wrapper recursively under its own lock.
- Exactly one matching existing bead is reusable; zero permits creation; multiple matches or mismatched immutable payload require reconciliation.
- After unknown command outcome, search/readback first. Never retry create merely because the HTTP response was lost.
- If the installed CLI cannot provide trustworthy exact lookup/readback after a crash, stop as ambiguous. Add a native idempotency facility to Beads as explicit prerequisite work rather than promise exactly-once delivery from a slug.

Preserve local history outside disposable worktrees. A durable worker journal is supplementary evidence, not the source of company authority. Database intents/attempts and external-ref readback are the reconciliation path.

### 3.5 Task, approval, and completion lifecycle

Keep one repair task for the episode, with multiple canonical runs when necessary. The builder run may finish successfully with a checked proposal, while the repair remains `awaiting_human`. Persist acceptance outside any expiring builder grant. A fresh admitted continuation verifies after acceptance; it does not inherit the old run's authority.

Do NOT map `proposal_created` or builder text success to a successful bead completion correlation. Existing native/auto/external finalizers currently stage linked successful work into `close_pending`; introduce a shared repair disposition hook before that behavior. Ordinary tasks preserve existing behavior.

For repair tasks, builder success records progress and parks the task through a legal existing human-wait/blocked transition. Inspect replayed state-machine rules first; if no legal non-runnable handoff exists, add one through the task event-sourcing contract and migration/tests, not a raw `UPDATE` or reuse of `close_pending` that cannot resume.

Human acceptance → fresh verification run → canonical successful verification result → successful completion correlation → `close_pending` → existing external close outbox → verified readback → existing final settlement. No fake agent run or synthetic terminal text is minted by a poller. Verification admission uses the normal task/run boundary with a narrow deterministic executor; it records its actual zero-model execution and permission checks.

Server-enforced closure predicate:

```text
repair_closeable =
  exact company/episode/bead/task/current terminal-run link
  AND candidate accepted by an eligible human
  AND accepted source + examples + dependency versions match verification
  AND candidate remains the active head (or explicitly reviewed supersession)
  AND verification has retrievable artifacts and a settled successful receipt
  AND approved regression fails on original version and passes on candidate
  AND all required existing/dependent examples pass
  AND no unresolved newer occurrence is attached to the episode
  AND current authority/cancellation/repair policy permits settlement
```

Check at completion correlation, outbox preparation, and final close settlement. Evidence has a digest and generation; reopening, rollback, dependency changes, candidate replacement, and newly attached failures invalidate the old close eligibility. The external worker publishes corresponding Beads gates through `br-governed`; passing prose gate notes alone never satisfy the server predicate.

If a head changes after external `br close` but before server settlement, record `reconciliation_required` and retain the task nonterminal. A governed reconciliation/reopen operation restores the bead when needed; never report repaired while the stores disagree.

Cross-ledger lock order is task → projection lock (when emitting a projection) → world → repair/verification → outbox. Acceptance/rejection paths for an associated repair acquire the task lock before their existing world lock. Ordinary world calls may take projection → world, but never acquire a task/repair lock afterward: their delivery rows are processed asynchronously. A settlement transaction takes the task and world locks before testing the exact active head and pending matching failure deliveries, then holds them through the receipt commit. Snapshot-then-check without synchronizing with head changes is insufficient. Also inspect relevant committed intake deliveries not yet attached to an episode; intake lag must not allow closure to overlook a newer failure. Keep these lock scopes short and document every participating path. If the existing authority procedures require another lock order, refactor the common seam first and prove the order with concurrent PG tests; do not bolt on an inverted lock.

Human rejection, expected-error resolution, cancellation, and retirement are separate reviewed dispositions. They can close work with an attributable non-repair reason under a dedicated disposition predicate, but cannot contribute a repaired/successful verification outcome to Flywheel metrics.

## 4. Data and transport contracts

Add additive migrations; reserve unused versions from the execution base immediately before authoring. Proposed filenames below are reservations, NOT confirmed globally unique migration numbers.

### Tables/projections

| Proposed table                       | Purpose and required invariants                                                                                                                                     |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `company_world_event_deliveries`     | Source event FK, consumer, policy revision, pending/leased/settled disposition; unique company/event/consumer; lease expiry and next attempt; append attempt events |
| `company_world_failure_contexts`     | Failure event → artifact IDs/digests for args, state, definitions and clock; company-bound FKs; explicit completeness/retention status                              |
| `company_world_repair_episodes`      | Company, definition, failed version, fingerprint, generation, enrollment/policy, current projected state, task/bead binding; unique active episode key              |
| `company_world_repair_occurrences`   | Immutable episode/source-event join; unique company/source event                                                                                                    |
| `company_world_repair_events`        | Append-only episode transitions with actor, task/run/candidate/receipt/artifact IDs, idempotency key and digest; projections update atomically                      |
| `company_world_repair_publications`  | Immutable create payload/external-ref, executor attempt and observation, resolution receipt; shared outbox execution primitives where possible                      |
| `company_world_repair_verifications` | Immutable pinned accepted snapshot, approved oracle, old/new evaluation artifacts, dependent checks, receipt, generation and verifier run                           |
| `company_world_projection_events`    | Immutable redacted source references with safe company sequence; incremental world/repair memory delivery                                                           |

All relationships use company-bound composite FKs, RLS, server-generated system receipts, and the repo's role/grant conventions. Projection rows may change through guarded server transitions; source/context bindings and evidence do not. Company erasure follows the existing cascade/retention policy. Repair state is workflow coordination, not another task ledger.

### Proposed routes (under the existing company prefix)

| Route                                            | Caller/semantics                                                                                                                                      |
| ------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /world/repairs` and `/world/repairs/:id`    | Authorized reader; bounded pagination, status and evidence references                                                                                 |
| `POST /world/repairs/:id/triage`                 | Human DRI classification, approved oracle/disposition; idempotent, current revision required                                                          |
| `POST /world/repairs/:id/retry`                  | Human-authorized bounded retry; records reason; no immediate inference bypass                                                                         |
| `POST /world/repairs/:id/verify`                 | Task/run-bound deterministic verification; exact accepted candidate and generation; never live state publication                                      |
| `GET /world/projection?after=<cursor>&limit=<n>` | Authorized memory reader; stable complete pagination and explicit retention gap                                                                       |
| Typed enrollment/worker publication routes       | Existing executor-auth model extended for repair-create attempts/observations; no raw command, DB path, arbitrary company, or caller-supplied success |

Prefer reuse of existing world request, proposal, acceptance, task admission, claim, and close routes; do not duplicate them. Add `repair_episode_id` to proposal metadata and validate it server-side against company/task/run/event/version; legacy unbound proposals remain valid but cannot close a repair.

Repair state projection:

```text
observed → needs_triage | queued | context_unavailable | policy_disabled
queued → publishing → ready | publication_ambiguous
ready → claimed → building → awaiting_human
awaiting_human → verifying | rejected | superseded
verifying → verified | verification_failed | stale
verified → close_pending → resolved
any nonterminal → paused | cancelled | exhausted | reconciliation_required
```

`paused` preserves the prior resumable stage. Transport retries operate beneath this state machine and do not consume model attempts. Legal transitions require persisted prerequisites; terminal dispositions remain distinguishable.

Example immutable Beads create payload (IDs are illustrative):

```json
{
  "schema": "hsm.company_os.world_repair_publication.v1",
  "companyId": "11111111-1111-4111-8111-111111111111",
  "episodeId": "22222222-2222-4222-8222-222222222222",
  "externalRef": "companyos-world-repair:11111111-1111-4111-8111-111111111111:22222222-2222-4222-8222-222222222222",
  "title": "Repair invoice-total: reproducible arithmetic failure",
  "type": "bug",
  "priority": 2,
  "labels": ["world-repair", "world-definition:invoice-total"],
  "acceptanceCriteria": "Eligible human acceptance; original approved regression red/green; dependent examples pass; current version matches verification; canonical receipt and external close readback retained.",
  "sourceEventIds": ["33333333-3333-4333-8333-333333333333"],
  "context": { "artifactId": "44444444-4444-4444-8444-444444444444" }
}
```

Exclude raw state, arguments, credentials, write history, and unrestricted artifact URLs from bead text. Resolve evidence under tenant authorization. Do not attach `company-os-auto` from an agent or just because `world-repair` is present.

## 5. Ordered implementation tasks

For each code task: add focused public-behavior tests, run and observe the intended failure, implement the minimum coherent slice, prove red/green by removing/restoring the fix, inspect the scoped diff, and run the relevant checks. Tests own/join workers and timers. Each numbered step below is a discrete action; tasks are dependency-sized slices, not estimates of total coding time. Commit only owned files after explicit-file local hooks; never stage unrelated work.

### Task 1 — Establish the integrated execution base

**Files:** Read both root `AGENTS.md` files, `Cargo.toml`, `config/company-os-plugin-ring.v1.json`, world/Pi docs and existing outbox/finalizer tests. Update this plan's execution provenance when implementation starts.

1. Resolve current branch ancestry and compare the living-world and Beads seams to the observed SHAs above.
2. Create/reuse a managed isolated worktree with the integrated base; port missing prerequisites as separately reviewed changes if necessary.
3. Inventory nearest instructions, migration versions, available Node/Rust/CLI versions, free build space, and existing failing checks.
4. Confirm current `br` external-ref lookup and gate policy semantics in an isolated fixture. Do not mutate the production ledger.

**Gate:** Correct source base, tenant ledger fixture, explicit baseline failures, and supported builds. A missing base is integration work, not a reason to stub world authority.

### Task 2 — Define repair contracts and deterministic eligibility

**Create:** `crates/hsm-api-contract/src/world_repair.rs`; `src/company_os/world_repairs/eligibility.rs`; `src/company_os/world_repairs/mod.rs` before any module declaration.
**Modify:** `crates/hsm-api-contract/src/lib.rs`, `src/company_os/mod.rs` only after files exist.
**Test:** Contract tests within the new contract module and pure eligibility tests.

1. Define schema/version, dispositions, limits, immutable publication/evidence DTOs, and stable failure fingerprint canonicalization.
2. Test reordered JSON objects produce identical keys; changed args/version/company do not; unknown fields and excessive inputs fail.
3. Test expected errors, missing snapshots, diagnostic lineage, rate limits, unknown errors, and ordinary same-agent failures have the specified dispositions.
4. Implement typed errors; avoid string matching of model prose.

**Run:** `bash scripts/cargo-reliable.sh test -p hsm-api-contract world_repair`; root pure tests after module wiring.

### Task 3 — Add durable episode, delivery, and context schema

**Create:** `migrations/20261010010000__world_repair_intake.sql` after version collision check; `src/company_os/world_repairs/store.rs`.
**Test:** `tests/world_repair_sql.rs` (new), real PG fixture.

1. Add company-bound tables, append-only event guards, active-episode uniqueness, publication identity and RLS.
2. Implement lease/attempt/retry transitions through server-owned procedures consistent with current migration conventions.
3. Test rollback atomicity, duplicate source delivery, concurrent active episode creation, lease recovery, tenant isolation and role denial.
4. Document indexes and bounds; never grant model principals raw ledger mutation.

**Gate:** A crash leaves pending durable work, not an orphan cursor or cross-company association.

### Task 4 — Retain exact failure context and enqueue intake atomically

**Modify:** `src/company_os/world_http.rs`.
**Create:** `src/company_os/world_repairs/capture.rs`.
**Test:** `tests/world_repairs_http/capture.rs` (new).

1. Refactor evaluation to expose the exact chosen world snapshot, state and `now_ms` without changing ordinary call semantics.
2. Persist private context artifacts and event→context bindings; add delivery rows in the event transaction.
3. Test large arguments currently omitted from public events remain reproducible through authorized artifacts.
4. Test artifact/receipt transaction failure, failed writing call, diagnostic failure, and capture policy disabled. No world write may leak from a failed call.

**Gate:** Every committed eligible failure has retained context and delivery; public payload remains redacted.

### Task 5 — Build transactional intake and bounded episode aggregation

**Create:** `src/company_os/world_repairs/intake.rs`, `src/company_os/world_repairs/tests/intake.rs`.
**Modify:** `src/company_os/world_repairs/store.rs`.

1. Lease pending deliveries by company; classify and append episode/occurrence/disposition events atomically.
2. Enforce enrollment, quotas, attempt policy, and active episode uniqueness.
3. Test bursts over 500 events, reverse commit order, overlapping workers, crash after lease, and restart.
4. Test identical recurrence coalesces; changed inputs and post-resolution recurrence do not silently disappear.

**Gate:** Every source event has one accountable disposition; no inference starts here.

### Task 6 — Add governed, recoverable Beads ensure/create

**Modify:** `scripts/br-governed.mjs`.
**Create:** `scripts/lib/world-repair-bead.mjs`, `scripts/world-repair-bead.test.mjs`.

1. Factor the existing mutation lock/anchor refresh so ensure can run exact lookup/create/readback under one lock without recursive locking.
2. Implement a typed ensure entrypoint with immutable external-ref and request digest; reject arbitrary DB selection and malformed payloads.
3. Pass descriptions through private temporary files and argv arrays, not shell interpolation.
4. Test real isolated `br`: two competing ensures, crash after create before response, wrong payload, duplicates created outside the wrapper, and unavailable readback.

**Run:** `node --test scripts/world-repair-bead.test.mjs`.
**Gate:** Repeated delivery returns one canonical bead, or a visible ambiguity requiring reconciliation. A slug alone is not deduplication.

### Task 7 — Publish through the company-bound executor

**Create:** `src/company_os/world_repairs/publication.rs` and `scripts/company-os-world-repair-worker.mjs`.
**Modify:** `scripts/company-os-beads-outbox-worker.mjs` only to extract/reuse executor transport/readback helpers if needed; keep its claim/close behavior intact.
**Test:** `scripts/company-os-world-repair-worker.test.mjs`; `tests/world_repairs_http/publication.rs`.

1. Add prepare/begin/observe/reconcile publication routes under existing executor authentication conventions.
2. Verify enrolled company, workspace/ledger identity and immutable payload before invoking ensure.
3. Link the observed bead to the episode only after exact external-ref readback and matching digest.
4. Test crash between external creation and server observation, rotated/revoked executor, cross-company request, lost response and duplicate worker.

**Gate:** External publication is durable and reconcilable; no direct network callback is trusted as proof of creation.

### Task 8 — Reuse the exact repair task in Beads projection

**Modify:** `scripts/sync-br-bv-company-os.mjs`, `scripts/sync-br-bv-company-os.test.mjs`, `src/company_os/bead_correlation.rs`, `src/company_os/flywheel_context.rs`.

1. Define one canonical task-creation point: extend sync so a world external-ref resolves the episode and creates/links its task atomically through a server-owned repair attach operation.
2. Use episode-specific provenance and task dedupe; do not create a second generic engineering task.
3. Map world-repair capabilities to actual builder agents/adapters, rather than hard-coding `owner_persona: codex` for all repairs.
4. Keep the current full-snapshot epoch and ranking freshness checks. Readiness additionally reflects triage, missing context and approved execution policy.
5. Test interrupted attachment, legacy beads, changed/removed labels, stale evidence and policy-disabled unattended work.

**Run:** `node --test scripts/sync-br-bv-company-os.test.mjs scripts/beads-ranking-consistency.test.mjs`.

### Task 9 — Express real work dependencies and preserve advisory ranking

**Modify:** `src/company_os/world_repairs/publication.rs`, `scripts/lib/world-repair-bead.mjs`, `src/company_os/flywheel_selector.rs` and its focused tests only where required.

1. Create blocking Beads edges only for verified work prerequisites, such as an approved helper repair needed by this repair. Function-call relationships alone are context, not automatic work blockers.
2. Cycle-check candidate dependency edges through the existing DAG helper/governed wrapper.
3. Preserve closed prerequisites as satisfied history. Reflect human-wait state in Company OS readiness without manufacturing a cycle of approval beads.
4. Test blocked work cannot claim; `bv` priority cannot override gates, budgets or authority; dependency completion makes work ready.

**Gate:** Priority is useful graph evidence, not a new authorization mechanism.

### Task 10 — Admit the builder through normal execution

**Modify:** `src/company_os/world_http.rs` world request specification; `src/company_os/world_repairs/dispatch.rs` (new); `src/company_os/flywheel_context.rs`.
**Test:** `tests/world_repairs_http/admission.rs`.

1. Build the task brief from redacted incident metadata and authorized artifact retrieval references.
2. Use existing claim/offers and task/run admission; bind exact episode, bead, agent, failed version, and attempt generation.
3. Advertise narrow world inspect/history/propose/repair capabilities. Do not permit accept, policy grant, arbitrary shell, or external IO in the world-only repair lane.
4. Verify live assignment, cancellation, oversight, provider/model, budgets, and enrollment before paid inference and recovery.
5. Test no enrollment, exhausted attempts, duplicate dispatch and stale grant do not submit additional model turns.

**Gate:** A repair is executed only after a recorded governed claim and fresh admission.

### Task 11 — Validate candidate linkage and preserve human review

**Modify:** `src/company_os/world_http.rs` proposal/accept/reject paths; `src/tools/world_tools.rs`; MCP `src/tool-definitions.ts` and `src/client.ts` on the chosen integration base.
**Create:** `src/company_os/world_repairs/candidates.rs`.
**Test:** `tests/world_repairs_http/candidates.rs`; focused MCP client tests.

1. Validate `repair_episode_id`, source failure/version, run/task binding and exact regression example server-side.
2. Retain the candidate's expectation as proposed until a person accepts it; reject cross-company forged `repair_of_error` metadata.
3. Acceptance atomically records the existing world decision plus repair transition; current-world rechecks remain authoritative.
4. Test dependent regression failure, superseded source, concurrent head change, second-person rules, rejected candidate and expected-error disposition.

**Gate:** An accepted version has a complete, attributable repair and oracle association.

### Task 12 — Park builder success without closing work

**Create:** `src/company_os/world_repairs/run_disposition.rs`.
**Modify:** `src/company_os/http_worker.rs`, `src/company_os/http_ops.rs`, `src/company_os/external_adapter.rs`, `src/company_os/task_terminal_settlement.rs`, `src/company_os/bead_correlation.rs`.
**Test:** Existing native/external linked-success tests plus `tests/world_repairs_http/handoff.rs`.

1. Add the shared task-locked disposition seam to every supported repair finalizer.
2. A successful builder proposal records progress and human wait; it does not stamp a bead-success correlation or external-close intent.
3. Route acceptance/rejection/timeout via durable task events; release builder resources and grants.
4. Resume with a new admitted run when necessary. Preserve normal Pi exact-tool approval continuation for calls within a live run; definition acceptance is a separate workflow event.
5. Test all execution lanes, restarts while waiting, expired builder token, cancellation and ordinary non-repair task behavior.

**Gate:** A successful agent answer alone can never make a world-repair bead closeable.

### Task 13 — Implement isolated deterministic verification

**Create:** `src/company_os/world_repairs/verification.rs`, `src/company_os/world_repairs/tests/verification.rs`.
**Modify:** `crates/company-os-world/src/world.rs` only if exact snapshot evaluation needs a public seam; reuse existing pure evaluator otherwise.
**Test:** `tests/world_repairs_http/verification.rs`.

1. Load approved original/candidate source, dependency snapshot, reproduction args/state/clock and human-approved expectation.
2. Run the approved regression on old and new definitions; run required original/dependent examples with buffered writes.
3. Hash and retain full reports and retrievable input artifacts; record pass/fail/incomplete and the exact snapshot identities.
4. Admit verification as a narrow deterministic Company OS run and settle through the real run finalizer; no model/provider invocation is needed.
5. Test live state is unchanged, changed dependencies invalidate evidence, missing retained context fails incomplete, time-dependent behavior is reproducible and fabricated reports cannot settle.

**Gate:** Old fails/new passes under the same approved regression; no verification call performs a live state mutation.

### Task 14 — Enforce world-repair closure in the authoritative ledger

**Create:** `src/company_os/world_repairs/closure.rs`; `migrations/20261010020000__world_repair_completion_guards.sql` after collision check.
**Modify:** `src/company_os/bead_correlation.rs`, `src/company_os/bead_outbox.rs`, `src/company_os/task_terminal_settlement.rs` and relevant SQL primitives.
**Test:** `tests/world_repairs_http/closure.rs`; existing outbox concurrency/settlement tests.

1. Enforce the complete close predicate at correlation, preparation and settlement, inside canonical task-first locking.
2. Include verification identity/generation in the close request hash and immutable receipts; conflicting idempotent replay refuses.
3. Reject stale/rolled-back heads, unrelated successful runs, missing artifacts, unresolved new incidents, revoked settlement authority and bare passing gate notes.
4. Support reviewed non-success disposition separately; do not fabricate a successful verifier run to close cancelled work.
5. Test acceptance-after-builder completion, concurrent new failure, external close before server crash, stale close replay and ambiguous readback.

**Gate:** Both Beads and task status are accurate; completion requires receipts, not model confidence.

### Task 15 — Publish Beads gates and reconcile stale external closes

**Modify:** `scripts/beads-verification-gates.mjs`, `scripts/company-os-world-repair-worker.mjs`, `scripts/company-os-beads-outbox-worker.mjs` if needed for shared reconciliation.
**Create:** `scripts/beads-verification-gates.test.mjs`.

1. Route every gate mutation through `node scripts/br-governed.mjs`; include the exact target transition when required by `br gate report --to`.
2. Configure actual required gates through the installed Beads gate-policy contract; a report without a required gate policy is insufficient.
3. Publish `world_candidate_accepted`, `world_regression_verified`, `world_dependencies_verified`, `world_completion_bound` with evidence references/digests. Record failed results as well as passes.
4. Invalidate or replace stale reports with current generation evidence; the server still checks actual artifacts independently.
5. Add typed governed reopen reconciliation for a bead externally closed against stale evidence, preserving original close history and reason.

**Gate:** Manual/raw gate text cannot trick Company OS completion; all bridge mutations follow repo governance.

### Task 16 — Replace direct Pi steward repair queuing

**Modify:** `services/companyos-pi-durable/src/agent.ts`, `src/company-os.ts`, `test/world.test.ts`, `test/bot-identity.test.ts`.

1. Keep world observation/memory projection; remove automatic insertion of independent repair turns by `absorbWorldEvents` when the coordinated loop is enabled.
2. Steward sees the authoritative episode/task state and points to it; builders arrive only through canonical admitted `/wake`.
3. Record a one-time reviewed cutover of legacy queued steward failures; link matching episodes or leave explicit legacy disposition. Do not silently discard existing inbox work.
4. Test restart, two steward bots, overlapping alarm sweeps, pending approval and repeated same-run wake produce one repair execution.

**Run:** `npm --prefix services/companyos-pi-durable run test -- test/world.test.ts test/bot-identity.test.ts`; `npm --prefix services/companyos-pi-durable run typecheck`.

### Task 17 — Make memory catch-up lossless and retain lineage

**Create:** `src/company_os/world_repairs/projection.rs` and a collision-checked projection migration.
**Modify:** DO `src/optchat/memory.ts`, DO `src/agent.ts`; local `services/companyos-durable/world.mjs` and `world.test.mjs` on the integrated base.

1. Implement the serialized commit-safe world/repair projection and backward-compatible paginated endpoint; no cursor based only on timestamp or auto-increment allocation before commit.
2. Atomically append memory entries and advance each consumer cursor. Key entries by authoritative source IDs; preserve existing selected view/frozen turns.
3. Project redacted queued/claimed/proposed/accepted/verified/closed/reopened/disposition events with evidence references.
4. Test >500 events, late commits, offline restart, hibernation, backfill/live overlap, revoked access and explicit retention gaps.
5. Add retrieval instructions: fetch current world/episode authority before mutation; a remembered acceptance can be obsolete.

**Gate:** Memory explains the repair without becoming a stale permission or success oracle. Full prompt-cache conformity remains separate work.

### Task 18 — Add repair status and human actions to existing surfaces

**Modify:** `web/company-console/app/lib/living-world.ts`, `app/workspace/world/page.tsx`; create `app/components/console/WorldRepairPanel.tsx` if needed.
**Desktop:** `external/company-os-desktop/crates/ui/src/company/world.rs`, `bots.rs`; shared transport/RPC files identified from the current desktop base before editing.
**Test:** `web/company-console/scripts/world-repair.test.mjs` plus focused production desktop transport tests.

1. Display incident count, bead/task links, owner, stage, next action, last error, candidate and verification evidence.
2. Distinguish waiting for review, permission refusal, resource pause, rejected repair and verified completion in plain language.
3. Offer eligible human triage/retry/disposition and exact existing accept/reject controls; expose no credential or arbitrary Beads command.
4. Test member/admin/agent capabilities, stale review, missing context and post-close rollback/reopen navigation.

**Gate:** People can complete review and audit the whole chain from either supported surface. Desktop shipping waits for its transport and UI checks; a Console-only pilot must be labeled as such.

### Task 19 — Wire feature composition, enrollment and worker lifecycle

**Modify:** `Cargo.toml`, `config/company-os-plugin-ring.v1.json`, `src/company_os/http_api/families.rs`, `src/bin/hsm_console.rs`, `scripts/company-os-up.sh`, `scripts/company-os-command-bootstrap.sh` as required.
**Create:** `docs/company-os/WORLD_REPAIR_FLYWHEEL.md`.

1. Keep world-repair producer inside the living-world family. Mount bridge routes under `beads-bridge` and selector behavior under `flywheel`; advertise cross-family availability explicitly instead of mounting disabled routes or assuming `full`.
2. Start company-bound intake/publication/reconciliation only for enrolled companies with required families; preserve read/triage when execution is disabled.
3. Implement worker lease heartbeat, restart/backoff, SIGTERM stop-and-join, health and readiness reporting. Starting the launcher does not grant missing permissions.
4. Test core-only, living-world-only, beads-only and full relevant composition; disabled lanes show capability unavailable.
5. Add enrollment preflight for exact ledger, agents, authority, artifacts, `br`/`bv`, budgets and execution adapter readiness.

**Gate:** No new ambient owner credentials or unconditional tenant polling at boot.

### Task 20 — Add outcome accounting and operational alerts

**Modify:** `src/company_os/flywheel_outcome_lineage.rs`, `src/company_os/flywheel_dynamics/outcome_attribution.rs` only to add attributable repair links without weakening existing censored outcomes.
**Create:** Repair metrics/reporting in `src/company_os/world_repairs/observability.rs`.

1. Report intake lag, publication ambiguity, repeated incident count, triage/review age, builder attempts/spend, verification failures, unresolved closures and mean repair time.
2. Count repaired outcomes only from verified canonical close settlement. Rejection/cancellation/supersession, missing evidence and ambiguous results remain distinct/censored where appropriate.
3. Notify on actionable stalled work, authority loss, exhausted attempts and reconciliation need; avoid unchanged poll chatter.
4. Do not automatically change ranking weights, skills or policy based on repair counts. Later learning enters existing reviewed eval/promotion paths.

**Gate:** Metrics cannot count builder text, proposal acceptance alone, or unobserved external status as success.

### Task 21 — End-to-end acceptance and fault injection

**Create:** `tests/world_repairs_http.rs`, `tests/world_repairs_http/` modules; `scripts/company-os-world-repair-smoke.sh`; `scripts/company-os-world-repair-chat-smoke.sh`.

1. Use disposable real PostgreSQL and a real isolated `br`/`bv` ledger; configure an enrolled company with bounded grants.
2. Install/accept a faulty invoice function; invoke it through HTTP to create the authoritative failure and retained context.
3. Drive intake/publication/sync/ranking/claim; assert exact task and episode IDs survive restarts.
4. Use a scripted provider for deterministic admission and repair workflow tests; human review is an authenticated human fixture, never an agent accept call.
5. Accept the corrected function; execute deterministic verification; publish gates; close through the real outbox; independently read Beads/task/world/evidence state.
6. Kill/restart after event commit, bead creation, task attachment, claim, proposal, acceptance, verification and external close. Also lose network responses and overlap workers.
7. Reopen durable memory and demonstrate source-event/repair retrieval through zoom and authoritative reads.
8. Separately run opt-in real-provider acceptance through the configured Pi adapter and human review surface. Local workerd plus real backend is acceptable initial proof; record cloud deployment as absent until actually performed.

**Gate:** Deterministic bridge acceptance passes without provider keys. Real-model, real-browser and real-desktop evidence are separate named checks, never substituted by mocks.

### Task 22 — Roll out, document evidence, and cut over

**Modify:** This plan's evidence section; new runbook; relevant world, bot and Beads docs. Update hosted handbook only via its sync contract if requested during execution.

1. Run shadow intake first, proving complete dispositions and projections while no beads/inference are created.
2. Enable Beads publishing for one explicitly enrolled company; human-initiated repair dispatch remains required.
3. Enable one bounded unattended builder after the prior stage's checks; keep human acceptance compulsory.
4. Enable multiple companies/agents only after isolation, capacity, fault-injection and storm controls pass.
5. Record exact versions, commands, source SHAs, receipts, artifact locations and unresolved limits.
6. Obtain deployment approval only after the concrete local implementation, evidence and rollout configuration are reviewable; do not treat this plan as deployment approval.

## 6. Verification commands and matrix

Run from the selected integrated execution root. Commands below are planned checks, not results. New test files/scripts exist only after their corresponding task. Use the repository Cargo wrapper and current documented PG fixture setup; never run these against production data.

```bash
# Existing baseline and composition contracts
node --test scripts/plugin-ring-contract.test.mjs
node --test scripts/sync-br-bv-company-os.test.mjs scripts/beads-ranking-consistency.test.mjs
node --test scripts/company-os-beads-outbox-worker.test.mjs
bash scripts/cargo-reliable.sh test -p company-os-world

# New focused bridge checks
node --test scripts/world-repair-bead.test.mjs scripts/company-os-world-repair-worker.test.mjs scripts/beads-verification-gates.test.mjs
bash scripts/cargo-reliable.sh test -p hsm-api-contract world_repair
bash scripts/cargo-reliable.sh test --no-default-features --features living-world,beads-bridge,flywheel,external-adapters,execution-lanes --test world_repair_sql
bash scripts/cargo-reliable.sh test --no-default-features --features living-world,beads-bridge,flywheel,external-adapters,execution-lanes --test world_repairs_http
npm --prefix services/companyos-pi-durable run test
npm --prefix services/companyos-pi-durable run typecheck
npm --prefix web/company-console run test:world
node --test web/company-console/scripts/world-repair.test.mjs

# New real local acceptance and separately opt-in model acceptance
bash scripts/company-os-world-repair-smoke.sh
bash scripts/company-os-world-repair-chat-smoke.sh

# Scoped hook command; replace paths with the exact owned files
bash scripts/check-before-commit.sh docs/plans/2026-10-10-world-beads-repair-flywheel.md
node scripts/shared-tree-doctor.mjs --attribute
bash scripts/agent-red-squigglies.sh
```

The chat smoke must require explicit paid-provider configuration and use disposable tenant data. A provider outage, missing authority, absent runtime or disk-guard exit is an incomplete/failed check, not a passing substitute. Native desktop build/test commands must be taken from its current `AGENTS.md` and pinned toolchain before execution, not guessed from this plan.

| Failure injection                                  | Required observation                                          |
| -------------------------------------------------- | ------------------------------------------------------------- |
| World SQL transaction rolls back                   | No delivery/episode falsely claims a committed source event   |
| Later event commits before earlier transaction     | Pending-row intake and serialized projection lose neither     |
| Two consumers claim same event/episode             | One occurrence binding and one active episode                 |
| Create succeeds, command response lost             | Exact external-ref readback recovers the original bead        |
| Duplicate external refs already exist              | Reconciliation required, no arbitrary winner                  |
| Builder says done without accepted candidate       | No completion correlation/close                               |
| Human wait exceeds builder grant expiry            | Fresh verification admission; no inherited authority          |
| Candidate/dependency changes after verification    | Stale evidence refuses closure                                |
| Verification evaluates a writing function          | Buffered writes only; live state byte-identical               |
| Agent supplies forged acceptance/report            | Server validation refuses, no gate success                    |
| New related failure arrives during close           | Generation check prevents false resolution                    |
| External close succeeds, server settlement crashes | Canonical readback/reconciliation; no second effect inference |
| External close occurred against stale evidence     | Nonterminal reconciliation and governed reopen/disposition    |
| Company enrollment/agent authority revoked         | New work refused; durable history retained                    |
| Artifact expires or context missing                | Incomplete reconstruction shown; cannot certify repair        |
| Worker restarts after a large event burst          | Complete catch-up without recent-window truncation            |

## 7. Rollback and recovery

- Disable unattended repair dispatch first; continue observing and preserving source events/intake evidence.
- Pause publication worker separately; pending intents remain recoverable and visible.
- Keep migrations additive and backward-readable. No down migration deletes episode history, artifacts, OptChat databases, or Beads work.
- Do not reactivate legacy direct steward scheduling automatically: that would recreate duplicate repair execution.
- Roll back world code only through existing human-approved head rollback. Code rollback does not undo external effects or world data; explicit eligible undo/checkpoint mechanisms retain their own authority.
- Reconcile externally changed beads with the exact operation/event history. Never reset `.beads`, overwrite a shared database, or force tasks terminal to make the dashboards agree.
- If a deployment removes a capability, show it unavailable and retain queued work for a compatible executor.

## 8. Implementation tracking and final handoff

Create a Beads epic only when implementation is authorized, using the governed wrapper. Suggested title: `Close the living-world repair flywheel`. Child work follows Tasks 1–22, split into focused slices as needed. Dependencies are the order above, with Task 18 UI and Task 20 reporting allowed after their API/evidence prerequisites; keep sequential execution unless the execution session authorizes parallel work.

Critical path: integrated base → contracts/schema → capture/intake → recoverable Beads creation → exact task projection → admission/candidate/handoff → isolated verification → authoritative closure → steward cutover → local acceptance → controlled rollout.

Before any implementation commit: inspect `git diff --cached --stat`, stage only owned files, run explicit-file repo hooks, and record each hook as passed/failed/skipped. Before push, run `bash scripts/check-before-push.sh` with `--rust` for gated Rust changes. Never bypass a hook or weaken its configuration.

Final delivery must include the implementation SHA, migration versions, operator enrollment/runbook, required capabilities and budgets, exact acceptance results, red/green regression evidence, crash/recovery evidence, tenant privacy checks, and any not-run build/model/browser/deployment checks. A plan completed is not a flywheel deployed.

### Plan-authoring verification

- Whitespace inspection: the no-index diff reported no whitespace diagnostics; its final exit status was 1 for the new-file comparison. A separate final text assertion checks trailing whitespace, NUL bytes, and the terminating newline.
- Explicit-file repository hooks passed on both the initial draft and closure-rule revision: merge conflicts, case conflicts, large files, and gitleaks. YAML, TOML, JSON, Ruff, shellcheck, rustfmt, and console oxlint skipped for no applicable files. Gitleaks reports its existing staged-diff scope, so this is not a claim that it independently scanned all untracked plan content.
- `node scripts/shared-tree-doctor.mjs --attribute`: exit 0, zero fatal findings, seven warnings for existing untracked migrations outside this plan.
- `bash scripts/agent-red-squigglies.sh`: exit 0; TypeScript safety passed for 793 source files/11 strict tsconfigs; two shared-tree warnings about an already changed generated architecture file and onboarding/front-door changes outside this plan.
- No implementation tests, real-provider calls, browser/desktop acceptance, cloud deployment, or Beads mutations ran for this planning task.

### Implementation provenance — 2026-10-10

Backend, publisher, Pi Durable, memory, and Console changes are in the managed worktree
`/Users/cno/.codex/worktrees/world-beads-repair/hyper-stigmergic-morphogenesisII`, branch
`codex/world-beads-repair-flywheel`, based on `3ddab5ec5abba36537eff37d4a554d07cb2d42c8`.
The separate native desktop repository is in `/private/tmp/world-repair-desktop`, branch
`codex/world-repair-surfaces`, based on `89137c6e00c1e3e798ee1b16977d3c54d5801d15`,
with local implementation commit `255df05e`. A durable patch and exact native
verification limits are in `artifacts/world-repair/`.
The shared original checkout and its unrelated edits were preserved. No production
ledger or shared database was changed by the acceptance fixtures.

Tasks 1–20 have source implementations in progress; unattended Pi dispatch still requires its authorized wake prompt, which automatic approval review has blocked pending exact builder destination and private-context scope. Modules were grouped by responsibility
rather than creating every illustrative filename in this plan: deterministic intake
is in `world_repairs/mod.rs`, verification in `verification.rs`, and separate modules
own publication, gates, reconciliation, projection, and outcome accounting. Task 21
uses a disposable PostgreSQL server, public HTTP flows, an actual scripted external
adapter and signed builder binding, plus separate real `br` ledgers for executor
side effects. This layered test does not claim a live Pi model or hosted rollout.
Task 22 provides the operations runbook and an opt-in supervised worker. Enabling
production publishing/unattended policy and a staged customer rollout require the
company operator's reviewed enrollment; they have not been performed.

Review corrections include task-first lock ordering; exact immutable close operation
proof bindings; policy snapshots held stable through settlement; bounded builder
attempts and verifier resources; and gates that cannot downgrade a completed
observation on replay. Identical enrollment and same-ledger pause/resume retain the
original authority receipt and record a new review receipt. Workspace, ledger, or
unattended authority changes refuse while repair work remains unresolved.

Explicit `rebase_dependencies: true` on a reasoned human retry/eligible triage pins
current accepted dependency heads for a fresh generation. Verification reproduces
both the original failure and the reviewed dependency context before checking the
candidate; a dependency-only disappearance is not repair success. Each retained
occurrence is checked, up to the explicit resource limits; exceeding the limits
pauses with a visible refusal rather than silently dropping examples.

Backend, Console, and native build/UI evidence is recorded in `artifacts/world-repair/VERIFICATION.md`. Episode-specific destination-authorized Pi dispatch and production rollout remain on HOLD.
