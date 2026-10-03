# Company OS pre-release remediation

Scope: close the Pi Durable / host-control-plane review findings against the
current source, then qualify the supported release entrypaths. Creating a task
list or passing a narrow suite does not establish release completion.

## Plan and acceptance evidence

- [ ] R1 — Separate access and refresh credential purposes at issuance,
  authentication, refresh, and revocation. Real database tests reject refresh
  credentials as ordinary bearer authority and access credentials as refresh.
- [x] R2 — Give dialogue storage actual exclusive ownership during recovery,
  reads, and writes. A concurrent opener cannot truncate a live partial append;
  waiting work completes and is joined by the tests.
- [ ] R3 — Make dialogue turn ingestion recoverable across every persistence
  boundary. Retry yields one complete turn, and repairs a missing completion
  receipt without duplicating messages or accepting conflicting payloads.
- [ ] R4 — Keep state-first mutation admission live through mutation and its
  actor-bound governance receipt. Close or explicitly gate the four reported
  governance-receipt gaps; prove revocation and receipt rollback behavior.
- [ ] R5 — Replace container unpublished-schema overrides with verified
  published migration provenance. An immutable image boots and upgrades in
  actual production posture without development exceptions.
- [ ] R6 — Reconcile reason-code, runtime-composition, receipt, and tenant
  inventories against the final candidate. Fix verifier coverage rather than
  merely adjusting baselines; generate tenant inventory from isolated schema.
- [ ] R7 — Complete the supported local and remote terminal/omp daily-driver
  paths with host-owned session and grant authority. Qualify login, status,
  logout, expired-grant recovery, and configuration precedence.
- [ ] R8 — Bound and persist CLI authorization exchanges; preserve explicit
  pending/unknown/failed states across restarts and deployment replicas.
- [ ] R9 — Freeze a clean candidate and execute Rust, Console, SQLx, security,
  recovery, image, clean-install, and market-readiness gates. Bind evidence to
  the candidate; preserve the blocked public-release label until proven.
- [ ] R10 — Reconcile release docs and ownership hotspots without introducing
  parallel policy or unsupported client claims. Keep Muse, general bots,
  unattended hosting and packaged desktop excluded until separately qualified.

## Execution notes

2026-10-02: Task list created from the completed review. Source tree is shared
and already dirty. Auth token-purpose and image provenance are assigned to
separate workers; the primary agent owns dialogue storage and integration.
No shared database migration, commit, publication, or deployment is authorized
as a routine verification shortcut.

The initial review produced concrete source evidence, not green release proof:
receipt scanner failed with four gaps and stale counts; tenant inventory was
stale; runtime-composition and reason-code tests failed; release digest refused
dirty source; local API and AgentChat listeners were unavailable. Revalidate
these against the final implementation rather than carrying old counts forward.

### Continuation evidence — 2026-10-02

R2 is implemented: filesystem recovery acquires an actual `fs2` exclusive lock,
and HTTP/extension readers share the same process-local session serialization
as writers. Nested store lifetimes in ingestion, continuation, and legacy
migration were corrected. The concurrent-open regression failed before locking
and passed afterward; the competing opener is joined and cannot truncate the
owner's partial append.

R3 storage is implemented and verified with the actual production modules:
`scripts/test-dialogue-storage.sh` passed **18/18**. Red evidence was observed
for marker-only lost turns, conflicting retries, interrupted batch replay, and
a complete frame missing its newline. Pending batches are bounded, validated
before acceptance, synced before frame writes, and replayed at open; new turns
retain the existing thread id and advance the selected branch.

R3 receipt reconciliation is implemented in
`crates/company-os-core/src/dialogue_receipts.rs`, called on every successful
turn ingest, including no-op retries. It serializes reconciliation in PostgreSQL
and reads the stored ledger so retention cannot manufacture a second receipt.
The isolated production-role regression runner is
`scripts/test-dialogue-receipts-postgres.sh`. **Its behavioral tests have not
run, and their red/green proof remains outstanding.** A run was stopped before
compilation when disk fell to 344 MiB; the runner now refuses below 4 GiB free.
R3 remains open until the real receipt failure/concurrency test and the
company-scoped HTTP ingest regression pass.

R5 publication verifier: `node --test
infrastructure/docker/verify-migration-release.test.mjs` passed **5/5**
(published release, unpublished commit, modified/extra/deleted migrations).
`bash scripts/company-os-infra-contracts.sh` initially failed because a second
contract still required the removed image allowlist. After correcting that
contract to require production posture and refuse overrides, it passed.
**No release image build, immutable-image boot, or upgrade test has run.** R5
remains open.

The complete working migration chain, including the partial refresh-purpose
migration, applied successfully in a disposable PostgreSQL 16 cluster through
the production migration role. This proves schema application only. R1's Rust
lifecycle integration and behavioral/security tests are still unfinished;
R4's transaction refactor is also partial. Neither is release-ready.

`bash scripts/cargo-reliable.sh check --lib` passed; after receipt extraction
and fixing the unused imports, the follow-up check also passed without warnings.
The final newline repair was separately compiled and tested by the storage
harness. `bash scripts/cargo-reliable.sh test --lib` refused with exit 78:
4,806,956 KiB available versus 25,165,824 KiB required. The guard was not
bypassed. `bash scripts/agent-red-squigglies.sh` passed. Shared-tree doctor
reported **0 fatal / 2 warnings**, both untracked migrations; no shared
migration, commit, publication, or deployment was performed.

Next runnable work: integrate the refresh-purpose lifecycle and state-first
HTTP transaction/receipt path, then run the isolated receipt and auth proofs
when build space is available. Preserve the **NO-SHIP** release status until
all checklist gates are qualified against a clean candidate.

The additional batch-validation and selected-branch tests were also proved red
by temporarily removing those two behaviors, restoring the exact source, and
rerunning the suite: **18/18 green**. Shell syntax checks and `git diff --check`
passed.

R6 was rechecked with the three source suites: **15/20 passed, 5 failed**.
The failures remain the receipt baseline (293 routes / 289 credited / 4 gaps,
versus 287 / 283 / 4 baseline), two reason-code assertions (the named code-mode
emitter has no observed value and `capability_denied` is not emitted there),
and two runtime-composition assertions (CLI options moved into the CLI module;
AgentChat now installs `CompanyOsSpillStore` directly on its executor).
Do not turn these green by dropping expectations or blindly changing counts;
follow the actual current emitters and live execution wiring before revising
contracts. The four receipt gaps are unchanged: execution-state prepare/settle
and workflow admit-next/approval decision.

### Continuation evidence — R6 and R8 — 2026-10-02

R8's host-owned exchange implementation is in the current working tree:
`POST /api/company/cli-auth/device-authorizations` persists bounded pending
device state; `POST .../lookup` returns only state and fixed scopes;
`POST /api/company/cli-auth/token-exchange` verifies PKCE or a device code and
releases the encrypted, already-issued grant for response-loss recovery.
`POST /api/company/companies/:company_id/human-access/cli-grants` binds human
approval to the host exchange and commits its governance receipt and session
in the same transaction. Device/browser codes are hashed, recoverable browser
codes and token responses are encrypted, scope sets are fixed, live exchanges
are capacity-bounded, and device lookups/polls have TTL and attempt bounds.
The three host routes now have explicit `specialized_auth` classifications in
`config/company-os-mutation-auth-classifications.json`. The Console `test:cli-auth`
suite passed **18/18**; Rust formatting, `git diff --check`, and JSON parsing
passed. The auth inventory now passes at **499 routes, 0 review-required, 0
classification errors**; receipt coverage passes at **293/293**. R8 remains
open: the Rust SQLx exchange behavior tests have not compiled or run, so
cross-replica persistence and constraints still lack real behavioral evidence.

R6 source-gate drift is corrected against the current implementation: reason
catalog, runtime-composition, and receipt tests passed **20/20**, and the
mutation-auth and mutation-receipt command-line checks both passed. The
committed tenant-isolation inventory remains stale relative to the working
migration chain, but regeneration/checking is blocked because neither
`--database-url` nor `HSM_COMPANY_OS_DATABASE_URL` is available. Do not edit the
inventory metadata without generating it from an isolated schema.

The broader mutation-auth adversarial unit test failed while making its
temporary source snapshot with `No space left on device`; its test-only Rust
route fixture passed. The combined reason-code/runtime-composition/receipt
suite passed **20/20**, and direct auth/receipt inventory checks passed. The
tenant check still refuses to start because neither `--database-url` nor
`HSM_COMPANY_OS_DATABASE_URL` is configured.

An initial Rust library check found four compile errors in separately dirty
worker/browser code: missing `PgPool`, a private `workspace_catalog` path, a
moved tool key, and a missing borrow at `wait_document_ready`. The source fixes
are now present: `PgPool` is imported, the single decrypt helper is re-exported
crate-privately, the tool key is borrowed, and the browser client is borrowed.
Targeted rustfmt, `git diff --check`, JSON validation, and
`bash scripts/agent-red-squigglies.sh` passed afterward. A follow-up incremental
`CARGO_BUILD_JOBS=1 bash scripts/cargo-reliable.sh check --lib` remained blocked
on Cargo's shared target-directory lock and was stopped; compilation after the
four source fixes is therefore **unverified**. The shared-tree doctor ran after
the final edits and reported **0 fatal / 6 warnings**, all untracked migrations.
At the latest check about **1.8 GiB** was free. The tenant check and Cargo SQLx
behavior tests remain unrun; the latter's 24 GiB guard is not bypassed.
Preserve **NO-SHIP** pending R1/R3/R4/R5/R7/R8/R9/R10 proof and a clean
candidate.

### Continuation evidence — R7 and R10 — 2026-10-02

R7's CLI stale-session handling now treats only the server's specific HTTP 401
invalid-refresh response as an ended credential: `status` reports an actionable
unauthenticated state, `logout` clears a credential the server says is already
ended, and API access clears it and requests a fresh login. Other 401/403
responses receive recovery guidance while retaining the credential, since a
403 can come from Console-to-API authorization rather than the user's session.
The six new regressions failed against the committed implementation (14/20
tests passed) and passed against the fix; the source suite passed **20/20** with
Node 24's native TypeScript stripping and a temporary resolver because this
checkout has no installed `tsx` or `typescript`. Package typecheck was not run
because `tsc` is unavailable. The provider-broker harness now creates real
signed expired and fresh run grants; the full suite passed with the expired
grant rejected before the temporary test executable named `omp` was invoked,
and the fresh grant reaching that same stub. This proves the broker's signed-
grant gate and handoff to its configured executable only; it does not prove
that real OMP started or was qualified. The new expired-grant assertion was
confirmed red when the verifier's expiry predicate was temporarily removed,
then the original production check was restored. The broker suite reported
`company-os-provider-broker tests passed`; disk stayed above 5 GiB. R7 remains
open pending configuration-precedence proof and local/remote daily-driver
qualification.

R10's release-candidate page now follows `supported-capabilities.json`: it
states NO-SHIP / `releaseGate=blocked`, limits the preview target to the
authenticated loopback API and Company Console, and labels SDK, Remote MCP,
Grok, OMP, Muse, packaged desktop, unattended hosting, and general bots as
deferred. It states the host/UI release invariant explicitly. The dated
readiness table is labeled historical, and its low-disk note no longer suggests
bypassing the release-test guard. R10 remains open for ownership hotspots and
final gate qualification. `git diff --check`, capability-ledger JSON parsing,
and `bash scripts/agent-red-squigglies.sh` passed. The shared-tree doctor
reported **0 fatal / 6 warnings**, all untracked migrations.

### Continuation evidence — R4 behavioral regressions — 2026-10-02

Added SQLx regressions for stale token revocation before state-first
prepare/settle, workflow admit-next, and approval decision; and for
governance-receipt failure rolling back successful state-first prepare/settle,
workflow frame admission, and workflow approval decision. The workflow
receipt-failure tests also retry after removing the injected failure and assert
exactly one committed receipt.
The tests are present but remain uncompiled and unrun: the first
`cargo check --lib --tests --locked` attempt could not start because `sccache`
was denied by the sandbox; retrying with `RUSTC_WRAPPER=` reached the root
crate, then was interrupted when free space fell to 889 MiB. No database URL
is configured, so the SQLx behavioral tests could not run in this session. A
second warm check again reached the root crate but produced no further output
for about four minutes; it was stopped with 1.5 GiB free, still without a
compile result.
`git diff --check` passed. The warning-only agent drift guard emitted one
source-without-test warning because its matcher recognized `tests/` directories
and `_test.rs` files but not `tests.rs`. The matcher now recognizes `tests.rs`;
the focused rerun passes. Shared-tree doctor reported **0 fatal / 4 warnings**,
all untracked migrations. R4 remains open until the Rust tests compile and run
against PostgreSQL; release remains **NO-SHIP**.
