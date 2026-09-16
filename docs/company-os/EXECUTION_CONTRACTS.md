# Execution contract evidence runner

This runner is an evidence collector, **not a release gate or proof of readiness**.
The five OMP²-inspired requirements remain open until their actual behavioral
populations are implemented, executed and independently reviewed.

## Safe default and execution

```sh
node scripts/company-os-execution-contracts.mjs --list
node scripts/company-os-execution-contracts.mjs --only kernel.resume_does_not_complete_cancellation_wait
```

Both commands only print a plan. Execution requires `--run`:

```sh
node scripts/company-os-execution-contracts.mjs --run --only kernel.resume_does_not_complete_cancellation_wait
```

The fixed catalog is `scripts/execution-contracts/catalog.mjs`. It currently
contains 14 exact existing Rust test selections and seven explicitly blocked
coverage gaps. Every report retains all 21 required entries. A passing subset
cannot yield an overall pass. Empty/unknown/duplicate selections are invalid.
There is no user manifest, old-report import, `--verify`, isolated precompiled
binary shortcut, or release-authority integration.

Database cases require both `--ack-disposable-database` and the explicit
`HSM_EXECUTION_CONTRACTS_DISPOSABLE_DATABASE_URL` environment variable. Supply
that variable securely outside shell history. **Use a dedicated disposable
PostgreSQL server/role, never a production server.** SQLx tests create and drop
databases and run the repository migrations. An acknowledgement cannot prove a
server is disposable; selecting the isolated server remains the operator's
responsibility. An ambient `DATABASE_URL` is never used as a fallback.

```sh
# Only after explicitly setting the isolated URL in the named variable:
node scripts/company-os-execution-contracts.mjs --run --ack-disposable-database --only revision.stale_snapshot
```

All Rust selections run canonical `scripts/cargo-reliable.sh test --offline
--locked ... -- --exact --test-threads=1 --format=pretty`. A numeric 24 GiB
free-space check runs before any build-capable child and again near launch; the
wrapper retains its own gate. No low-disk override is exposed or inherited.
Rustup automatic installation and Cargo network access are disabled. Missing
dependencies/toolchains are blockers, not permission to download or substitute
an old binary. Existing disk availability does not prove a future build will fit.

## What the report means

- Case states are `passed`, `failed`, `blocked`, or `not_run`. Full overall
  status is `passed` only when every required case passes; otherwise it is
  `failed` if a case failed, or `incomplete`.
- One exact named libtest result, one recognized successful summary, exit 0,
  zero failed/ignored/measured tests and untruncated output are required for a
  case pass. Zero tests, wrong identities, unknown output, signals, timeouts and
  nonzero exit cannot pass. Filtered-out unrelated tests are not represented as
  covered: only the named selection is attributed.
- Reports include run/schema/time identifiers, canonical case definitions and
  catalog hash, requested argv, executable/toolchain identity, source SHA-256s,
  per-test names/results and resource blocks. Child environment values are not
  serialized. The child environment is allowlisted rather than inheriting
  arbitrary HSM/provider/database/Cargo settings. Logs redact database URLs and
  their credentials; fixed schema, case identities and numeric fields stay intact.
- Executed cases bind to one common source revision. The first-party source
  population conservatively includes every tracked file and every nonignored
  untracked input, without extension filtering: embedded config, web,
  schemas, docs and extensionless fixtures can affect behavior. Regular files
  are hashed in streaming chunks. Typed inventory entries distinguish regular
  files, symlinks, gitlinks, nested repositories and explicitly excluded agent
  worktrees; directories are never passed to a file stream. Gitlinks bind both
  the index-pinned commit and actual HEAD, then recurse into their real dirty and
  nonignored-untracked files. Missing/uninitialized required repositories block
  explicitly. Other nested repositories are recursively admitted (including an
  unborn HEAD), except `.codex-worktrees/` separate agent checkouts: those are
  recorded as `outside_authority`, not compiled inputs of this checkout. A
  dependency on such a checkout needs deliberate admission before qualification.
  Symlinks bind their target text. In-repository file targets also bind content;
  directory targets bind the admitted repository inventory. Targets outside the
  repository/inside excluded worktrees, or directory targets with unadmitted
  ignored content, block instead of being silently followed or skipped.
  Git-ignored build/state files are excluded unless tracked;
  optional local Cargo/rust-toolchain configs are included when present. Other
  ignored/generated inputs are outside this inventory and need explicit admission
  before qualification if consumed. Unreadable inputs fail closed. Checks
  before/after each execution and at run completion reject missing, changed or
  added inputs and mixed revisions. This is snapshot checking, not a filesystem
  freeze: use a stable checkout to obtain evidence. Reports are historical
  observations, not an authenticated attestation or evergreen current proof.
- Each child has bounded captured output (1 MiB), a 30-minute deadline and a
  one-second cleanup observation window. Every direct-child exit, including a
  normal exit, checks the owned Unix process group and kills any residual group.
  Leaving a residual group fails the case even if cleanup subsequently succeeds.
  Timeout or SIGINT/SIGTERM also kills the group. A cleanup confirmation requires
  direct-child reaping, closed output streams and observed process-group absence;
  group/pipe state still unresolved at the deadline is `unconfirmed` and cannot
  pass. Successful group cleanup does **not** establish cleanup of descendants
  that escaped that group. Platforms lacking this group observation cannot qualify
  cleanup through this runner. Subsequent cases
  are not launched after an interruption. No universal process confinement is
  claimed.

Stdout contains the JSON report. Plan mode exits 0 without claiming evidence;
run mode exits 1 unless the full required population passes. Usage errors exit 2.
Every run-mode report is also written with exclusive creation under
`docs/company-os/evidence/execution-contracts/`. Its SHA-256 is embedded in the
filename and printed to stderr. Artifact publication happens only after final
source-coherence checks, so the artifact itself cannot perturb the measured input
snapshot. Historical `/private/tmp` logs are not durable evidence and are not
accepted as substitutes.

## Coverage deliberately still missing

Existing tests cover narrow kernel, serialization, joined transport, macOS
process-group cancellation, stale hashline snapshot and selected real SQLx
scheduler/terminal scenarios. They do not qualify:

- Complete producer classification and receipt-failure uncertainty propagation.
- Bounded cleanup finality and continued claim/budget fencing on uncertainty.
- Public read/receipt snapshot consistency and revision-aware publication across
  all participating writers, including no-clobber creation.
- Complete concurrent claim, budget reservation and duplicate-free settlement.
- Full-schema restore, required extensions, tenant isolation and permissions.
- Real crash reconciliation and committed-data durability.
- Reproducible streaming/projection performance and retained-memory measurements.

The existing backup-restore script proves representative objects and roles,
not the full schema. The ledger-role adversarial script can silently build old
and current binaries; it is **not launched** here. Its eventual adapter requires
attributable prebuilt old/current migrator and console binaries plus explicit
isolated prerequisites. Catalog gaps must be replaced only by adequate actual
tests, not source patterns, synthetic SQL output or reporter fixtures.

## Executor producer migration (not rollout-qualified)

The TypeScript executor migration uses `hsm.executor_execution_evidence.v2`
for run facts and `hsm.vendor_mcp_evidence.v2` for vendor records. Example facts:

```json
{
  "schema": "hsm.executor_execution_evidence.v2",
  "outcome": { "status": "unknown" },
  "cleanup": "confirmed",
  "phase": "finished"
}
```

This means the local owner confirmed cleanup, but the external outcome still
needs reconciliation. It does **not** mean failure, rollback, or permission to
repeat an effect. Conversely, a successful effect does not prove cleanup.
`not_started`, `succeeded`, `failed`, `unknown`, and `legacy_unverified` describe
outcome knowledge. Boolean-only legacy records retain their reported boolean
inside `legacy_unverified`; the compatibility `success` field is a projection,
not completion authority. Cleanup is separately `not_required`, `confirmed`,
`unconfirmed`, or `unspecified`; unspecified is not confirmation.

Run success requires confirmed or not-required cleanup. Governed output also
checks tool records and contradictory/unsupported evidence. Waiting describes a
nonterminal interaction, not a successful terminal result. Only explicitly
declared structured evidence is interpreted; human-readable output is not
parsed for authority. The trusted local cleanup callback is separate from the
worker's returned JSON, so a backend cannot forge it by adding evidence fields.

Within one executor process, unresolved records are not evicted to admit more
work. Active executions reserve enough bounded capacity to retain uncertainty
if they fail; exhausted capacity refuses new admission. Waiting also requires
cleanup finality before it can authorize a resume. This is not a durable
reconciliation service: these fences do not survive process restart.

These records are bounded, transient executor observations. PostgreSQL remains
the durable authority. Rust RLM and vendor readers require exact executor/vendor
v2 schemas, retain typed run/tool fields, and stop on unresolved cleanup or
outcomes. Code-mode tool-result frames require
`hsm.code_mode_tool_result.v2`; boolean-only or unsupported frames are retained
as unresolved evidence and cannot continue the cell. This source-level atomic
producer/reader migration is not deployment evidence: rollout still requires a
current joined verification and coordinated release. No database durability is
claimed from TypeScript tests.

No-build focused verification from `services/executor` uses the installed loader:

```sh
TSX_DISABLE_CACHE=1 node --import tsx --test src/execution-evidence.test.ts src/execution-boundary.test.ts src/mcp-http.test.ts src/mcp-response.test.ts src/mcp-run-evidence.test.ts
node node_modules/typescript/bin/tsc --noEmit --incremental false
```

Do not substitute `npm test` or `npm run build` on a disk-constrained host:
their sandbox build hooks have different resource requirements. Real sandbox
and code-mode process tests are additional populations, with platform and
confinement prerequisites; a skipped Linux case is not Linux evidence.

## Scoped Console streaming baseline

From `web/company-console`, use the existing Console test loader:

```sh
node --disable-warning=ExperimentalWarning --expose-gc --experimental-strip-types --import ./scripts/register-tsconfig-paths.mjs ../../scripts/execution-contracts/streaming-baseline.mjs --phase after
```

This uses the actual `streamAgentChat` parser and awaitable writer with a
synthetic, pull-based provider. It makes no real network request. Fixed small,
large, and slow-writer fixtures report ordered event/full-text correctness,
reader release, fixture backlog, elapsed time, sampled RSS/heap, optional
post-GC deltas, and selected source/fixture/host hashes. It exits nonzero if an
observed contract fails or the scoped source snapshot changes. After the final
source-coherence check, it writes the complete report to the same durable
hash-addressed evidence directory as the canonical runner and prints the path
and SHA-256 to stderr.

The implementation's before/after run found matching order and text, but a
reader lock retained before the fix. Reader release passes after the fix;
public regressions also prove a consumer error stops delivery and retains its
original identity. Existing response/line buffer limits remain in place.

One sample per fixture is not a speedup or leak-freedom result. Memory includes
runtime/import/fixture instrumentation; backlog excludes socket/provider/UI
queues. This does not measure Rust EventSink, durable terminal delivery, or
complete dependency provenance, and it does not close the catalog's full
streaming gap or grant release authority. Detailed session measurements are in
`docs/plans/2026-09-08-omp2-execution-contracts.md`.

## Reporter verification boundary

```sh
node --test scripts/company-os-execution-contracts.test.mjs
```

The public `runReporterFixture` and `runReporterFixtureSequence` APIs own real
temporary Node child processes that stand in for external process output. Their
reports are permanently labelled `reporter_fixture_only` and `incomplete`.
These tests validate reporting, failure handling and provenance semantics only;
they are **not Company OS execution evidence** and cannot replace the catalog.

This implementation session observed red→green failures for nonzero children,
zero selected libtests, ignored tests, missing source prerequisites, changed
source, truncated output, subset coverage, empty CLI selection, interruption,
short numeric credentials and mixed source revisions. No Rust compilation or
database execution was performed for this runner under the low-disk constraint.

Spec-review regressions additionally reproduced passing evidence after embedded
tracked config/untracked web input changes, and normal-exit success with a live
same-group ignored-stdio descendant. Both are now rejected; the latter descendant
is killed and group absence observed. An escaped descendant retaining output is
separately reported unconfirmed at the bounded cleanup deadline.

Type-aware inventory follow-ups reproduced `EISDIR` for an initialized gitlink
and unsupported-directory-symlink failure. Tiny real Git fixtures now cover
pinned/actual commits, dirty/untracked submodule content, missing submodules,
directory targets, nested repositories and the explicit agent-worktree boundary.
An unchanged admitted inventory passes its fixture case; a changed admitted
input invalidates it. Parsed untrusted test names receive credential redaction
alongside raw output. No full inventory/hash scan of the large shared checkout
was performed under the low-disk resource constraint.
