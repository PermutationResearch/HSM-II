# pgrust authoritative-database evidence

Decision: **not qualified**. The analytics pilot is not evidence that pgrust can
replace the Company OS ledger. Qualification was requested on 2026-09-08.

## Live result — 2026-09-08

The first-stage suite ran to completion after the authorized Mole-1 cache
cleanup. It exited **1**, correctly preserving failed and blocked gates.
Evidence: [report.json](../../runs/pgrust-proof/proof_56294cc4dda34a39987dbae04840277f/report.json).
The run snapshots all 417 migrations and hashes. No production database was used.

| Requested evidence | PostgreSQL 16.15 control | pgrust 0.2 candidate |
|---|---|---|
| Full schema/migrations | All 417 passed | 12 passed; migration 13 failed on full-text-search catalog support |
| Required extensions/indexes | vector IVFFlat/HNSW and pgcrypto probes passed | pgcrypto passed; vector index probe failed because IVFFlat is absent; HNSW was not reached |
| Company tenant isolation/permissions | Canonical fixture and signed-context/permission probes passed | Blocked by incomplete schema; generic RLS/read-only probe passed |
| Company concurrency/settlement | Run-authority race and outbox replay passed; full Rust claim/budget/terminal suites not run | Company-level probes blocked; synthetic claim/budget/settlement races passed |
| Crash and restoration | Primitive SIGKILL and separate-cluster dump/restore passed | Primitive SIGKILL and separate-cluster dump/restore passed |

The pgrust migration failure is in
`20260407100000__memory_fts_kind_context_notes.sql`, at the English full-text
GIN expression index:

```text
ERROR: XX000: find_expr_references_walker (dependency.c):
regconfig/regdictionary literal; tsearch catalogs unported lane
```

The independent vector probe failed with:

```text
ERROR: 42704: access method "ivfflat" does not exist
```

Company OS actually requires IVFFlat in
`20260412153000__memory_engine_substrate.sql`; this is not only an optional
benchmark feature. The migration chain was not modified or bypassed to force
compatibility. These are observed blockers for the pinned candidate image,
not claims about every future pgrust version.

Both primitive crash checks used `fsync=on`, `synchronous_commit=on`, and
`full_page_writes=on`. The acknowledged row survived; the uncommitted row did
not. Each dump restored into a distinct cluster and preserved the tested data,
receipt count, RLS filtering, and read-only denial. This is **not** full Company
OS restore, power-loss durability, or crash-during-real-settlement qualification.

Recommendation: retain PostgreSQL as the authoritative ledger. Keep pgrust
experimental; address these compatibility blockers before attempting the
remaining Company OS qualification gates. No authority cutover was made.

All four proof containers were stopped cleanly after the run. Their volumes
and reports were retained. Both original analytics pilot containers remained
healthy.

## Storage recovery history

The first setup attempt failed before creating the proof containers:

```text
Docker pull: failed to perform sync ... input/output error
Runner: ENOSPC: no space left on device, mkdir .../runs/pgrust-proof/.../migrations
```

macOS had approximately 104–116 MiB available. Only the two re-downloadable
Colima installer cache files created for this pilot were removed, recovering
about 400 MiB. The dedicated VM was stopped and restarted; database volumes
were retained. Approximately 0.5 GiB remained, below the new 2 GiB admission
floor for this suite.

The user then authorized a Mole-1 dry run followed by cleanup. The full dry
run estimated 2.46 GB; a reviewed targeted pass used Mole's safe-removal,
protection, and whitelist helpers instead of applying package removals or
application-data cleanup. It removed rebuildable Chrome, sccache, node-gyp,
Homebrew, Cargo archive/git, npm, and chrome-devtools caches. A second dry run
and apply removed 1.7 GiB of downloaded Cargo registry sources after checking
that no Rust compiler was active. Python and Spotify paths were protected and
skipped. No company data, backups, toolchains, or repository build artifacts
were deleted. Removed caches are recoverable by downloading/rebuilding them;
future Rust builds require network access.

Free host space rose from approximately 0.5 GiB to 3.6 GiB after cleanup, then
was 2.4 GiB after pulling the control image and retaining proof databases.
This remains a constrained host, not enough for the 24 GiB root Rust build gate.

The original analytics containers recovered and both were healthy. Read-only
queries returned 100,000 rows from PostgreSQL heap, pgrust heap, and pgrust
columnar tables. This is bounded evidence from a real disk-full/VM-restart
incident, not a controlled full-schema crash or power-loss proof. The original
analytics report remains under `runs/pgrust-pilot/`.

## Reproducible first-stage runner

With at least 2 GiB free on the host and a healthy Docker VM:

```bash
node scripts/company-os-pgrust-proof.mjs up --context colima-hsm-pgrust-pilot
node scripts/company-os-pgrust-proof.mjs run --context colima-hsm-pgrust-pilot
node scripts/company-os-pgrust-proof.mjs status --context colima-hsm-pgrust-pilot
node scripts/company-os-pgrust-proof.mjs stop --context colima-hsm-pgrust-pilot
```

`up` and `run` refuse with exit 78 before contacting Docker when host free space
is below the floor; a small preflight refusal report is saved if disk permits.
This is a minimum admission check, not a reservation against other sessions
consuming space. The existing analytics pilot is a different Compose project.

The proof project has its own containers, volumes, and private network with no
published ports. It uses the exact Company OS PostgreSQL 16/pgvector image as
the control and the previously tested pgrust v0.2 digest as the candidate.
Both have fsync, synchronous commit, and full-page writes checked before a
crash test. Only proof containers receive SIGKILL. `stop` retains evidence and
volumes; nothing is automatically deleted or promoted.

Each run snapshots the actual working-tree migration files (417 at initial
inspection) and their SHA-256 hashes, plus the canonical role bootstrap script.
Both engines receive the same snapshot. Migrations run in order, one transaction
per file, through `company_migration_login` with the migration capability role.
The first failure records the filename, hash, number applied, and server error;
dependent full-schema checks become blocked. The chain is not patched, skipped,
or silently run as superuser to force a pass.

The first-stage runner contains these checks; the live result above distinguishes
executed probes from full-schema checks blocked by migration failure:

- Canonical role bootstrap and the complete migration chain.
- Required vector extension, IVFFlat/HNSW index creation, nearest-neighbor output,
  and pgcrypto digest checked against an independent Node SHA-256 result.
- Existing `company_os_ledger_roles_adversarial.sql` fixture, real LOGIN signed
  tenant context, positive visibility, foreign-row hiding, forged GUC rejection,
  transaction context expiry, read-only denial, and migration-role escalation denial.
- Real `agent_runs` authority race, requiring one winner and one SQLSTATE 23505.
- Real executor outbox begin/settle replay: one attempt, one result, one applied
  event; a changed-evidence replay must fail with SQLSTATE 23514.
- Separately labeled primitive races for SKIP LOCKED claims, budget admission,
  and atomic settlement. These use observed database barriers and joined clients.
- Primitive committed/uncommitted writes across SIGKILL and restart, then a
  pg_dump/restore into a different cluster with data, receipt, RLS, and ACL checks.

Reports and logs go to `runs/pgrust-proof/<run>/`. A failure produces a nonzero
exit and preserves evidence. Missing checks cannot yield a qualification result.
Failed full migrations do not prevent independent primitive probes, but passing
those probes does not substitute for Company OS tests.

## Remaining qualification gates

The first-stage runner deliberately reports these as blocked rather than
claiming that simpler SQL probes cover them:

1. Rust/SQLx integration and application-level claim admission, budget-cap
   enforcement, exact terminal retry, and stale-generation race tests. Reuse:
   `tenant_helper_signed_context`, `append_only_event_ledgers`,
   `concurrent_different_claim_keys_leave_exactly_one_live_operation`,
   `selector_enforces_configured_capacity_and_budget_without_soft_scoring`,
   `native_exact_terminal_retry_is_idempotent`, and
   `terminal_link_reopen_race_cannot_reuse_stale_generation`. These require an
   explicitly disposable test connection and the existing Rust test toolchain.
   The repository's macOS root-test build guard requires 24 GiB free disk.
2. Full-schema restore and the canonical role graph/ownership/membership contract,
   followed by rerunning tenant, permission, replay, and terminal-receipt-chain
   checks on the restored Company OS database. The primitive restore manually
   provisions a fixture role and is not this proof.
3. Controlled crash during real Company OS settlement, verifying exact run/task/
   receipt state and reconciliation behavior; repeated crash schedules and
   deployment-appropriate host-failure, replication, and point-in-time recovery tests.

Relevant existing specifications:
[database authority contract](DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md),
`scripts/company-os-ledger-role-adversarial.sh`,
`scripts/company-os-backup-restore-test.sh`, and
`src/company_os/task_terminal_settlement/tests/terminal_link_reopen_race_regression_tests.rs`.

Global Company OS database lane credentials can select any existing tenant;
HTTP principal authorization determines whether the requester may do so. Signed
SQL context prevents transaction-level tenant mixing and must not be described
as a complete substitute for principal authentication.
