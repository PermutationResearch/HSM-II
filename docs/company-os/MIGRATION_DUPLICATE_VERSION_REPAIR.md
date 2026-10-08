# Repairing duplicate migration copies

Read this before upgrading a database that may have applied one of the removed
migrations below. Applies to any database migrated by a `main` build from
before commit `8824c184` (run-fork) or before the `human_authority` removal.

## What was removed

| Removed file | Kept file | Why |
| --- | --- | --- |
| `migrations/20260808120000__run_fork_workspace_promotions.sql` | `migrations/20260808130000__run_fork_workspace_promotions.sql` | Byte-identical. `src/company_os/run_fork.rs` names `20260808130000` the schema authority. |
| `migrations/20261003020000__human_authority_runtime_boundary.sql` | `migrations/20261001030000__human_authority_runtime_boundary.sql` | Byte-identical. Both were on `origin/main`. |

Two migrations with the same body cannot both run: the second `CREATE` fails
with "already exists". A fresh database therefore failed at the second copy.

`20260808120000__workflow_frames.sql` keeps its name and checksum. It shares a
version with the removed run-fork copy, not with the kept one.

## Which databases need the repair

sqlx records each applied migration in `_sqlx_migrations` keyed by version,
with the SHA-384 of the file bytes. Look for the removed versions:

```sql
SELECT version, encode(checksum, 'hex') AS checksum
FROM _sqlx_migrations
WHERE version IN (20260808120000, 20261003020000);
```

* **No rows:** nothing to do.
* **`20260808120000` with checksum `910e930680ff72cf…`:** the August run-fork
  copy was applied. The repair re-keys it to `20260808130000`.
* **`20261003020000` with checksum `8b35c1e71c2a…`:** the October copy was
  applied. The repair re-keys it to `20261001030000`.
* **Only `20261001030000` present:** the common path. The repair is a no-op.

Without the repair, a binary built after the removal stops at startup with
`VersionMissing` (the recorded version has no embedded file). A database that
reaches `20260808120000` with the wrong checksum stops with `VersionMismatch`.

## Procedure

1. Take a backup of the database (`pg_dump` or a PITR snapshot). The repair
   changes ledger rows only, but it is the step you cannot undo cheaply.
2. Stop every binary that migrates or serves this database.
3. Run the repair as the migration login:

   ```bash
   psql "$MIGRATION_URL" -v ON_ERROR_STOP=1 -f scripts/migration-duplicate-version-repair.sql
   ```

   It matches on version and checksum, so a row moves only if it records the
   exact body the kept file carries. It is idempotent. If both versions of a
   pair are recorded, it stops with an exception and changes nothing for that
   pair; resolve that case by hand before going further.
4. Start a binary built from the commit that removed the copies. Startup
   applies any remaining pending migrations, such as `20260808120000` for a
   database that never had the August run-fork copy.

## Verification

`scripts/migration-duplicate-version-repair-test.sh` builds the legacy ledger
states above on a disposable Postgres 16 + pgvector cluster, runs the repair,
and checks that the ledger then matches `migrations/` exactly: same versions,
same checksums, nothing pending or orphaned. It also checks that a second run
is a no-op and that a database with both versions recorded is refused. It is
not part of CI; it needs a live cluster.
