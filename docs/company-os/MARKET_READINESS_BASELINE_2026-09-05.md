# Company OS market-readiness baseline — 2026-09-05

Status: **release gate closed**. This is a baseline and closure plan, not a
release approval.

## Reproduction identity

- Git revision: `f6de7f733a60cdcb5da0afaa72bc1a3ceb9f1578`
- Branch: `fix/company-os-fixture-isolation`
- Tree: dirty shared working tree; the report measures the exact working tree,
  not the committed revision alone
- API input: `http://127.0.0.1:3847`
- Console input: `http://127.0.0.1:3050`
- Authoritative run: [`runs/market-readiness/20260905T091737Z/report.md`](../../runs/market-readiness/20260905T091737Z/report.md)
- Run mode: outside the restricted sandbox so `sccache` and Playwright could
  use their normal host facilities

The command was:

```bash
HSM_CONSOLE_URL=http://127.0.0.1:3847 \
HSM_COMPANY_CONSOLE_URL=http://127.0.0.1:3050 \
bash scripts/company-os-market-readiness.sh
```

`HSM_EVAL_RELEASE_CANDIDATE`, `HSM_EVAL_RELEASE_BASELINE`, and
`HSM_VELORA_LIGHTHOUSE_RESULTS` were deliberately left unset because no genuine
artifacts were present. Supplying placeholder paths would have produced a less
truthful baseline.

## Gate results

The authoritative run exited `1`: 8 of 13 gates passed and 5 failed.

| Gate | Result | Evidence and classification |
| --- | --- | --- |
| Command registry | PASS | 116 commands; zero validation errors |
| Company OS status | FAIL | API/runtime health was unavailable; live-release-lane blocker |
| Console TypeScript | PASS | `tsc --noEmit` exited 0 |
| Console tests | PASS | complete configured Console test chain exited 0 |
| Rust library check | PASS | exited 0 with one `dead_code` warning for `resolve_document_brand_profile` |
| Agent red squigglies | PASS | exited 0 |
| Console lint | PASS | exited 0 |
| Dependency boundaries | PASS | zero failures; four documented frozen-wrapper warnings remain non-blocking |
| Mutation-auth inventory | PASS | 437 routes; zero review-required, classification, or unmatched-scope findings |
| Fixed-budget eval release matrix | FAIL | genuine candidate and baseline matrix bundles do not exist |
| Velora lighthouse evidence | FAIL | frozen definition exists; operator result records do not |
| AgentChat endpoint gate | FAIL | Console was unavailable in this run |
| Workspace browser smoke | FAIL | all five routes returned `ERR_CONNECTION_REFUSED` because the Console was unavailable |

The earlier same-day run
[`runs/market-readiness/20260905T074024Z/report.md`](../../runs/market-readiness/20260905T074024Z/report.md)
proved that status and browser smoke can pass on this host. Its AgentChat log
resolved company `0af683d6-f3f5-486d-940b-b5836ca795dc` to retired model
`openrouter/stealth/ox-alpha` and received HTTP 502. The release lane therefore
needs both reproducible service lifecycle and a live adopted model; merely
restarting the Console is insufficient.

## Isolated five-role release-lane recipe

`config/company-os-isolated-release-lane.env` is the checked, inert environment
recipe for the next live-lane proof. Its default target is the explicitly named
non-operating database
`127.0.0.1:55432/hsm_company_os_release_lane`. It binds that one target to the
five distinct LOGIN principals `company_release_runtime_login`,
`company_release_migration_login`, `company_release_executor_login`,
`company_release_reconciliation_login`, and
`company_release_readonly_login`. Those principals must already exist with the
capability grants specified in
[`DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md`](./DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md).

Run the deterministic, no-PostgreSQL contract first:

```bash
node scripts/company-os-isolated-release-lane-contract.test.mjs
```

Then, in the same Bash session that will run the separately authorized release
checks, collect all five URL-encoded passwords from the operator or secret
manager without echoing them and source the recipe exactly as follows:

```bash
release_lane_secret_names=(
  HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED
  HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED
  HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED
  HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED
  HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED
)
for release_lane_secret_name in "${release_lane_secret_names[@]}"; do
  read -r -s -p "${release_lane_secret_name}: " "$release_lane_secret_name"
  printf '\n'
  export "$release_lane_secret_name"
done
source config/company-os-isolated-release-lane.env
unset release_lane_secret_name release_lane_secret_names
```

The password inputs must be URL-encoded already; the recipe rejects empty
inputs and raw URL delimiters. An operator may set `HSM_RELEASE_LANE_HOST`,
`HSM_RELEASE_LANE_PORT`, and `HSM_RELEASE_LANE_DATABASE` before sourcing to use
another explicitly named isolated target. The recipe refuses
`hsm_company_os`, partial lane configuration, malformed URLs, duplicate LOGIN
principals, and any host/port/database divergence. It also exports
`HSM_COMPANY_OS_IGNORE_ENV_FILES=1`, so repository `.env` files cannot replace
the checked lane. Sourcing performs no network call, PostgreSQL connection,
migration, service start, or file write.

Rollback for the recipe itself ends at the current shell environment. Exit the
shell, or remove every value it introduced and every password input:

```bash
unset HSM_COMPANY_OS_IGNORE_ENV_FILES
unset HSM_COMPANY_OS_DATABASE_URL HSM_COMPANY_OS_MIGRATION_DATABASE_URL
unset HSM_COMPANY_OS_EXECUTOR_DATABASE_URL HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL
unset HSM_COMPANY_OS_READ_ONLY_DATABASE_URL
unset HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED
unset HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED
unset HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED
unset HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED
unset HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED
unset HSM_RELEASE_LANE_HOST HSM_RELEASE_LANE_PORT HSM_RELEASE_LANE_DATABASE
```

There is no database rollback or cleanup action in this artifact because it
never creates or mutates database state. If a later, separately authorized
step provisions the isolated database or starts services, stop those services
and clean up that explicitly named target through the approved operator
runbook; never infer authority to drop a database or role from sourcing this
recipe.

## Missing gate-instrument evidence

The release-candidate contract requires
`bash scripts/company-os-sacred-loops.sh` against an isolated database, but the
current `scripts/company-os-market-readiness.sh` does not invoke or report that
step. A 13-of-13 report would therefore still be weaker than the documented
release claim until `hsm-th1.8.4` is complete.

The operating database was not migrated or repaired during baseline
collection. The current release-candidate notes report a migration checksum
mismatch and require operator-approved repair. Starting a new runtime against
that database would not have been a safe diagnostic action.

Remote CI is also not current release evidence. Existing Bead `hsm-b3he`
records that GitHub Actions jobs are rejected before execution because of the
organization billing/spending state. Its acceptance criteria now require a
real passing run for the release revision.

## Prioritized closure graph

All newly discovered release work is recorded under `hsm-th1.8`, the canonical
cutover and rollback gate.

1. **Operator/existing P0 prerequisites**
   - `hsm-b3he` — owner/assignee `cno`: restore GitHub Actions billing and
     obtain real CI evidence.
   - `hsm-fzy0` — owner `cno`: make five-lane database isolation fail closed and repair the
     migration/checksum path through the approved mechanism.
   - `hsm-6j5k` — owner `cno`: prove the unattended native worker executes its mandatory
     first tool and fails loudly when it cannot.
2. **Reproducible live lane — `hsm-th1.8.1`, owner `cno`, assignee `codex`**
   - Depends on `hsm-fzy0` and `hsm-6j5k`.
   - Makes status, one real AgentChat turn, and browser smoke green without
     touching the operating database.
3. **Gate integrity — `hsm-th1.8.4`, owner `cno`, assignee `codex`**
   - Depends on `hsm-th1.8.1`, `hsm-fzy0`, and `hsm-6j5k`.
   - Adds the isolated sacred-loop proof to the market-readiness report.
4. **Fixed-budget runtime evidence — `hsm-th1.8.2`, owner `cno`, assignee `codex`**
   - Depends on `hsm-th1.8.1`.
   - Produces digest-bound baseline and candidate bundles for all 18 required
     cells with at least five samples per cell.
5. **Buyer-facing evidence — `hsm-th1.8.3`, owner/assignee `cno`**
   - Depends on `hsm-th1.8.1` and `hsm-th1.8.2`.
   - Produces all 30 operator-collected case-arm records for the frozen Gestion
     Velora lighthouse.
6. **Cutover — `hsm-th1.8`**
   - Rerun every local, live, evidence, sacred-loop, CI, independent-review,
     and rollback gate against one pinned candidate before release approval.

## Final reproduction command

After the closure graph is complete, the evidence-backed market gate is:

```bash
HSM_CONSOLE_URL=http://127.0.0.1:3847 \
HSM_COMPANY_CONSOLE_URL=http://127.0.0.1:3050 \
HSM_EVAL_RELEASE_CANDIDATE=runs/eval-release/candidate/matrix.json \
HSM_EVAL_RELEASE_BASELINE=runs/eval-release/baseline/matrix.json \
HSM_VELORA_LIGHTHOUSE_RESULTS=runs/gestion-velora-lighthouse/results \
bash scripts/company-os-market-readiness.sh
```

That command is necessary but not sufficient until the sacred-loop gate is
wired into the script and the remote CI and rollback evidence attached to
`hsm-th1.8` are green.
