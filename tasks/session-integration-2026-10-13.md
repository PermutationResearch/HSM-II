# Pending session integration — 2026-10-13

Run identity: `01a134ae-session-integration-20261013`.

Goal: assemble the pending application deliveries in an isolated candidate,
build the full Rust API and Company Console, and exercise public runtime flows
against fresh and upgraded temporary PostgreSQL databases. Preserve unrelated
shared edits and the operating database.

## Plan and scope

1. Freeze the shared pending source bytes and index provenance; classify already
   integrated, superseded, product, and operational/artifact paths.
2. Preserve cached main history and merge genuine changes three ways against
   their old session base. Add patch-unique elicitation and hook deliveries.
3. Resolve source/migration conflicts, reproduce build/runtime failures, and
   repair the candidate with regression evidence.
4. Run hooks, full product builds, and fail-closed live-flow checks; bind the
   verification receipt to the exact integration tree.

Candidate workspace:
`/Volumes/HSMAuditBuildCache/session-integration-20261013-01a134ae`.

Source base: `0784b69a20e15cae6fe4c7810ce79173123fdbff`.
Integration baseline: cached `origin/main`
`8a0c4463f848b58e1d0f121b44aff34c54bdf73c`.

Remote refresh **failed**: `remote: Repository not found.` / `fatal: repository
'https://github.com/PermutationResearch/HSM-II.git/' not found`. No claim of
current remote publication is made.

## Initial evidence

- Source HEAD is an ancestor of cached main, with 633 commits missing from its
  local base. Local main is an ancestor of cached main, 58 commits behind.
- The 619-path inventory contained 129 byte-identical already integrated paths,
  208 differing paths, and 281 paths absent from cached main, plus the SDK
  submodule's local working edits. An absent path can be an obsolete restoration.
- Cached main has 539 migrations; the source filesystem has 497. Preserve the
  44 baseline migrations missing from the old checkout.
- A read-only migration-owner transaction confirmed the operating database has
  version `20261013010000`, description `desktop agent assignment scope`,
  checksum `04bf2488944be01a08357095e32dea2855ed0a4bd27ef57e2a9d86577c8cadf6e8e5e12a9d23874f625ad6f243c40665`.
  Cached main assigns that same version to `company_erasure_outbox`.
  The operating ledger was not modified. Preserve the applied original;
  private candidate history requires a separate forward change and shared
  rollout requires explicit history reconciliation.
- The outside-agent consent migration was absent from the queried operating
  ledger and is older than the baseline migration head `20261013010200`.
- Sacred-loop tests currently swallow connection errors and return successfully
  without running assertions. Enabled verification must fail closed.
- The Rust console currently loads dotenv despite
  `HSM_COMPANY_OS_IGNORE_ENV_FILES=1`. Repair that boundary before runtime proof.

Patch-unique missing commits, in dependency order:

- `bb59c32f55f81d69dd6c408be5ce6cb935ea5769` — human-only one-shot executor elicitation.
- `7157c5f378a0a8ab09ff3bf2d1a1fe2e39a71d0a` — Console elicitation relay extraction.
- `c3c2586322e2314bc4c8d1dfee4b21c5368ddd53` — safe hook dispatch and rustfmt guidance.
- `552ed2673d98389c23aae4dfd5d25142652bb1a5` — precise hook-skip explanations.

The retired Claude company runner and obsolete authority/WIP snapshot merges
must not be restored wholesale. Shared operational/history/marketing artifacts
are preserved in their source locations and classified in the snapshot manifest.

## Verification state

Integration in progress. Full builds, candidate migration replay, and live app
checks have **not passed yet**. Record executed commands and exact outcomes here
when they run. Evidence from the earlier workflow-fixture tests is not evidence
that this combined application works.

## Candidate verification checkpoint

Active isolated checkout: `/private/tmp/company-os-integration-active-01a134ae`,
branch `codex/session-integration-20261013`. The frozen source snapshot and
classification manifest remain on the external evidence volume.

- All 73 initial text conflicts resolved; missing elicitation and hook
  deliveries applied in their owned scopes.
- SDK dirty files are byte-identical to pinned baseline `a42b737`; isolated SDK
  contract46 operations, Python4 tests, TS checks/build, Node8 tests and examples
  passed. No duplicate SDK commit needed.
- MCP build/tests297 passed; executor185 passed/21 platform skips; Claude28
  passed; desktop-MCP/agent-chat-harness/vendor-cli builds passed.
- Fresh541 migration replay and539-baseline+2-forward upgrade replay passed
  on disposable generated-role PostgreSQL. Receipt:
  `/private/tmp/company-os-pending-schema-proof-01a134ae/schema-proof.json`.
  This is schema-only exploratory evidence; the complete application is not
  verified yet.
- Workflow tests13/13 passed outside the shell sandbox; sandboxed PG tests
  failed initialization with `shmget ... Operation not permitted`.
- Root-owned explicit-path hooks passed for133 files; Console oxlint skipped
  there because no Console paths were passed. Final staged hooks pending.
- Rust full binary build was refused by unchanged disk guard, exit75:
  `759556 KiB free is below1572864 KiB`. Idle cache relocation preserves
  bytes externally and will recheck open files before replacing directories.
- Broader auth/receipt tests exposed9 classification errors after helper
  extraction and stale receipt baselines; repair underway. Provider protocol
  and binding tests timed out in sandbox, not counted as passes.

The operating database, source index and unrelated session work are untouched.
No full backend or production Console build/runtime pass is claimed yet.

## Current verification checkpoint

- Production Console Next16.4.0 webpack build, explicit TypeScript check and
  standalone packaging passed. Full suite:721 passed,16 skipped,0 failed.
  HTTP smoke served the operator login and its CSS successfully. These do not
  replace the combined backend/database/browser acceptance, still pending.
- Completed standalone artifact was copied to the local owned LaCie folder
  and verified byte-for-byte across46,355 paths before reclaiming only that
  generated candidate copy. Archive SHA256:
  `5819514190f60abbe1024d5ea0afb5e058c1b6cd08c0b20806999924a31d745f`.
  Production runtime output remains available through the Console `.next`
  symlink into the candidate Git artifact directory.
- Provider readiness10/10, private runtime guard5/5, architecture/inventory17/17,
  and papercut7/7 tests passed. Enabled sacred-loop connection failures now
  fail closed; its compiled regression remains pending the Rust build.
- Authority inventory reports574 routes,0 errors,0 unknown helpers and0
  guard-only claims. Receipt inventory covers326/326 mutations. Final combined
  inventory regression suite is being completed separately.
- Two genuinely idle generated Rust caches were archived and fully verified
  before reclaiming their source copies. Other chats' active build caches and
  source files were preserved. Temporary free-space guard remains1572864KiB.
- First backend build retry was stopped by the unchanged watchdog, exit75:
  `1487300 KiB free is below1572864 KiB`. A new full-feature retry uses the
  preserved completed cache, global dev debug0, incremental disabled, one job,
  and a private candidate executable output. No full backend pass is claimed.
- Public full-stack acceptance runner is prepared: isolated Keychain, generated
  five-role DB credentials, normal operator sign-in, signed desktop and CRM
  exchange, task write/read, authority refusals, rendered UI and backend restart.
  It has not yet run against the compiled combined backend.

The original operating ledger collision still requires separately reviewed
history reconciliation before rollout. No operating database mutation, remote
push or production promotion occurred in this integration.
