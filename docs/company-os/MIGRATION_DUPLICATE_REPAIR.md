# Duplicate migration files from the PR #48 merge

**Read when:** a database refuses to start with `VersionMismatch` or
`VersionMissing`, a fresh database fails with `_sqlx_migrations_pkey` or
`already exists`, or `scripts/migration-version-guard.mjs` reports a duplicate
version or identical contents.

## What was wrong

The integration merge `6f764570` (PR #48) brought back two pairs of migration
files that the repository already carried:

| Removed file | sha384 (first 16 hex) | Kept file |
| --- | --- | --- |
| `20260808120000__run_fork_workspace_promotions.sql` | `910e930680ff72cf` | `20260808130000__run_fork_workspace_promotions.sql` (same bytes) |
| `20261003020000__human_authority_runtime_boundary.sql` | `8b35c1e71c2a5aba` | `20261001030000__human_authority_runtime_boundary.sql` (same bytes) |

`20260808120000` is also the version of `workflow_frames`, which is a different
file and stays. Both removed files were published on `origin/main`, so the
removal is a new publication, not a rename of unpublished work.

Keeping `20261001030000` follows the copy that reached main first (`688b15cf`,
2026-10-01); `4a84cb7d` (2026-10-03) brought the second copy. Keeping the 130000
run-fork copy matches pre-#48 main, where the 120000 slot held `workflow_frames`.

sqlx stores a SHA-384 checksum of each file's bytes. It checked against the
published `sqlx-core` 0.8.6 source, `Sha384::digest(sql.as_bytes())`. Identical
bytes give identical checksums, which is what makes the repair below safe.

## Intentionally left alone

- `local_history_compatibility_noop` (versions `20260615190000`,
  `20260618120000`, `20260619120000`) and `scenario_reports_economics_append_only`
  (`20260730060000`, `20260828080000`) share a name but not a version. Each file
  says why it exists. sqlx keys on version, so these are not collisions, and they
  are on pre-#48 main.

## Fresh databases

Nothing to do. Roles come from `infrastructure/docker/postgres-init/10-company-os-roles.sh`,
which runs before migrations, as in every install.

## Existing databases

Find out which state each database is in:

```sql
SELECT version, description, encode(checksum, 'hex') AS sha384
FROM _sqlx_migrations
WHERE version IN (20260808120000, 20260808130000, 20261001030000, 20261003020000)
ORDER BY version;
```

| Rows present | State | Action |
| --- | --- | --- |
| `20261001030000` only, or none of these | Normal | No repair. Deploy. |
| `20261003020000` (sha384 starts `8b35c1e7`) | Human-authority copy applied under the later number | Run the repair. |
| `20260808120000` with sha384 starts `910e9306` and no `20260808130000` row | Run-fork copy applied under the old number | Check the precondition below, then run the repair. |
| `20260808120000` with sha384 starts `bad9320f` (`workflow_frames`) | Normal | No repair for this row. |
| Anything else | Unknown | Stop. Do not edit the ledger. Restore from backup and investigate. |

**Precondition for the run-fork case.** The repair relabels the row so that
`workflow_frames` at `20260808120000` runs as pending on next start. Confirm
its objects do not already exist, because a relabel onto existing objects would
fail mid-migration:

```sql
SELECT to_regclass('public.company_workflow_frames');  -- must be NULL
```

If it returns a table, stop and investigate. Those objects were applied under
some other version.

### Repair

1. Back up the database first, and keep the backup with the previous image digest:

   ```bash
   pg_dump -Fc -f "company-os-before-ledger-repair-$(date +%Y%m%d%H%M).dump" "$MIGRATION_DATABASE_URL"
   ```

2. Run the repair as the migration lane, in one transaction:

   ```bash
   (echo 'SET ROLE hsm_company_migration_owner;'; cat scripts/company-os-migration-ledger-repair.sql) \
     | psql -v ON_ERROR_STOP=1 -1 -f - "$MIGRATION_DATABASE_URL"
   ```

   The script changes a row only when its checksum equals the surviving file's
   bytes, and raises an exception on any other state. That aborts the whole
   transaction. On databases in the "Normal" state it does nothing.

3. Re-run the state query above. Expected results:
   - `20261003020000` absent, `20261001030000` present.
   - `20260808120000` carries the `bad9320f` checksum, and `20260808130000` is present.

4. Start the binary built from this commit. Startup refuses any applied version
   without a matching source file (`VersionMissing`) or with a different checksum
   (`VersionMismatch`). If it starts, the ledger is consistent with source.

### Rollback

Restore the backup from step 1 and run the previous image digest. The repair
changes only ledger rows, but the previous image cannot run against the repaired
ledger. Restoring the dump is the supported rollback.

## Guards

`scripts/migration-version-guard.mjs` now refuses:

- two files that share a sqlx version (existing check); and
- two files whose bytes are identical under different versions (new check).

It runs in `.githooks/pre-commit` and `.githooks/pre-merge-commit` against the
index, and in `scripts/agent-red-squigglies.sh` against the working tree. Its
tests are `node --test scripts/migration-version-guard.test.mjs`. That test is
not in any CI workflow or pre-push gate, so run it by hand when changing the
guard.

## Evidence

Run in a scratch Postgres 16.15 cluster with pgvector 0.6.0, using a harness
that applies each file in sqlx's filename order, one transaction per file, as
`hsm_company_migration_owner`, and writes an sqlx-shaped `_sqlx_migrations` ledger
with SHA-384 checksums. This harness is not sqlx itself; it reproduces the same
ledger behaviour.

- Pre-fix tree: stops at `20260808120000` with `duplicate key ... "_sqlx_migrations_pkey"`,
  matching the issue. The role bootstrap had to run against each new database first, because
  schema privileges are per database.
- Post-fix tree: 505 files apply on a fresh database with 505 ledger rows and 505 distinct
  versions.
- Constructed ledgers, each checked with the startup-style rules:
  - human-authority under `20261003020000`: refused (`VersionMissing`), repaired, then clean;
  - run-fork under `20260808120000`: refused (`VersionMismatch`), repaired, then clean and
    the pending files applied;
  - pre-#48 state: upgraded with no repair.
- Schema dumps (`pg_dump -s`) of the repaired databases match the fresh database,
  apart from pg_dump's random `\restrict` tokens.

Not verified: a real production or shared database. The state-table checksums are
those of this repository's files, and nothing here ran against a live installation.
