# World repair flywheel verification

Backend acceptance is passing. Unattended Pi dispatch is still blocked on the
reviewed wake prompt and exact destination/context authorization. Production has
not been deployed or enabled. The full native application build and isolated
native UI smoke passed.

| Scope | Result and limits |
| --- | --- |
| PostgreSQL repair acceptance | **6/6 passed** in run seventeen: intake, publication replay/pause, tenant-safe lossless projection, attempt/company limits, signed builder→human acceptance→canonical verifier→gates/close→stale reconciliation→human retry/fresh claim. Both acceptance-before-handoff and handoff-before-acceptance passed. |
| Existing public HTTP baseline | **24/24 passed**, including Pi admission/runtime, grant authority and expiry, approvals, history redaction, and undo/state limits. |
| Fault probes | Both exact legacy guard probes reached their intended failures: stale-pending reconciliation and committed-pause admission race. Restored implementations passed the full repair suite. |
| Claim recovery regression | Removing the repair preflight/rollback fix failed at `fresh claim after explicit human retry` with `beads_evidence_not_current`. Exact source restoration and the matching saved good binary passed the public sequence (**1/1**). |
| Real Beads/worker subset | **18/18 passed** in the final PostgreSQL smoke, using disposable real ledgers. |
| Node integration suite | **92/92 passed**: governed mutation/recovery, worker dispatch identity, gates, full sync, and supervision. No Node source changed afterward. |
| Pi Durable | **101 tests across 10 files passed**; TypeScript check passed. Workerd emitted a nonfatal alarm/internal-error teardown diagnostic; exit 0. No live provider/model smoke occurred. |
| Durable memory | World **17** and memory **14** tests passed. Removing lossless paging reproduced 100 versus 603 retained events; restoration passed. |
| Console | Model/enrollment **10 tests** and TypeScript check passed. Actual headless Chrome acceptance **1/1 passed** against isolated Next and controlled API fixtures. Removing the panel made that browser test fail; restoration passed. No live company mutations occurred. |
| World evaluator | **24/24 passed**; no evaluator source change. |
| Signed world grant | Task-bound alias regression failed with the old comparison, then passed with the canonical alias. Actual signed HTTP proposals passed in the final PostgreSQL cycle with the world-only `company_os:tools` scope. Human acceptance/rejection stays outside the builder tool ceiling. |
| Native desktop | Local source commit `255df05e`, four files, durable patch adjacent. DTO/projection **4 tests** and validated request seam **1 test** passed; mapper removal failed the lineage assertion. Formatting/diff passed. Full pinned Rust 1.97.0 application build passed (exit 0, 21m 36s; 43 warnings). Actual native UI smoke passed against a fresh isolated profile and synthetic API: visible accepted status/lineage, empty-reason retry blocked locally, correct verification route and visible 403 refusal. This was not a successful live verification or production review. |
| Integration review | Independent spec/quality reviews covered admission fences, lock ordering, immutable identities, policy snapshots, stale closure, claim refusal receipts/recovery, handoff/acceptance, and the narrowly constrained retry claim trigger. No definite static blocker remains in that reviewed scope. |

The final PostgreSQL smoke exited 0. It used a disposable PostgreSQL 16 server,
serialized tests, and the compiler-emitted integration executable. It did not
apply migrations to a shared database or enroll a production company.

The layered acceptance uses a real loopback scripted external adapter and signed
MCP HTTP proposal, plus separate real `br` side-effect tests. It does not establish
a single live Pi/model/Beads/hosted production cycle.

## Failure history retained

Earlier PostgreSQL acceptance passed 3/5. Subsequent runs exposed fixture
assignment delegation, a nonexistent `tasks.source` query, normalized-source and
context-reference assumptions, missing signed HTTP tool scope, and a digest
format mismatch. Later runtime checks found a missing fixture completion
callback, a live-builder verification conflict, repair builders left pending
external closure, and a missing accepted-episode projection. Those were fixed
and covered by the passing public cycle.

Run fifteen passed 4/6 and reproduced the old SQL claim guard blocking a reviewed
retry. Migration 20261010022000 narrowly permits only the same reviewed builder's
exact current-generation key past an immutable historical applied claim. Ordinary,
current-generation, and unresolved claims remain blocked. Run sixteen's cached
rerun passed 6/6 but 19/24 baseline tests: the unreleased repair event constraint
omitted `undone`. It now preserves all nine prior event kinds and adds seven
repair kinds; run seventeen passed 6/6 and 24/24.

One running shell script was edited during its Cargo subprocess, disrupting Bash
read offsets. The script passed syntax checks and its cached rerun executed
acceptance; the papercut is recorded. Earlier disk-guard stops and deliberately
cancelled owned queued builds are not reported as passing. The 1.5 GiB guard and
machine build queue were never bypassed.

## Checks and remaining rollout gates

Applicable staged checks have passed: merge/case/large-file checks, YAML, JSON,
shellcheck, gitleaks, rustfmt, and Console oxlint. TOML and Ruff had no matching
files and were skipped. Native framework hooks were absent and skipped; native
formatting/diff and seam checks ran explicitly. Nothing was pushed, so pre-push
checks were not run.

The shared-tree doctor reported 0 fatal conditions and 0 warnings. Scoped backend
drift passed earlier; the broader backend/Console scan exited 0 with one warning:
this integration base lacks two required SDK TypeScript paths. Console/Pi
TypeScript checks passed separately; the broad scan is not a full safety pass.

The runtime Pi wake prompt edit was rejected by automatic approval review because
future private repair-context retrieval requires exact payload/destination
authorization. See `PENDING_PI_WAKE.md`. No prompt edit or external wake occurred.
The owner explicitly affirmed HOLD until one company, builder, registered Pi URL,
and repair episode are named and the exact fields are authorized, without
standing access or future-episode permission. The local binding identifies a
company, but builder UUID/Pi URL, deployment target,
workspace and ledger remain unresolved; configured credentials returned 401 for a
read-only agent lookup. No production enrollment or supervised worker enablement
occurred.

Primary session logs: `/private/tmp/world-repair-pg-seventeenth.log`,
`/private/tmp/world-repair-claim-regression.log`,
`/private/tmp/world-repair-claim-red.log`, `/private/tmp/world-repair-claim-green.log`,
`/private/tmp/world-repair-node-complete.log`, `/private/tmp/world-repair-pi-final.log`,
`/private/tmp/world-repair-browser-red.log`, `/private/tmp/world-repair-browser-green.log`,
`/private/tmp/world-repair-native-build-final.log`, and native fixture logs in
`/private/tmp/world-repair-native-smoke-run.CHCYXY`.

Re-run backend acceptance: `bash scripts/company-os-world-repair-smoke.sh`.
Operations and opt-in rollout: `docs/company-os/WORLD_REPAIR_FLYWHEEL_OPERATIONS.md`.
