# PostgreSQL point-in-time recovery plan

This is the production plan for Company OS PostgreSQL. Logical backup/restore remains the portability proof; PITR is the disaster-recovery path.

## Objectives and ownership

- RPO: 5 minutes maximum committed-data loss.
- RTO: 60 minutes to a verified read-only recovery, 90 minutes to controlled write cutover.
- Owner: database on-call; incident commander approves the target time and cutover.
- Evidence: retain the base-backup manifest, WAL archive continuity report, restore transcript, integrity queries, and cutover timestamp for every drill.

## Source configuration

Enable `wal_level=replica`, `archive_mode=on`, `archive_timeout=300s`, and an `archive_command` that uploads each WAL segment to encrypted, immutable object storage. The command must be idempotent and return success only after a checksum-verified upload. The five-minute `archive_timeout` is a hard maximum, not a batching target: reject configuration above 300 seconds. Alert if `pg_stat_archiver.failed_count` increases, `last_archived_time` is older than five minutes, or archive storage has less than 30 days retention.

Take a `pg_basebackup --format=tar --wal-method=stream --manifest-checksums=SHA256` at least daily. Encrypt with a separately managed key, copy to a second failure domain, and run `pg_verifybackup` before cataloguing it. Retain seven daily and four weekly bases; retain the WAL needed to recover from the oldest retained base.

## Restore runbook

1. Declare the incident, freeze Company OS writes, and record the last known-good transaction time in UTC.
2. Provision an isolated PostgreSQL instance at the same major version and restore the newest verified base backup before the target.
3. Create `recovery.signal`, configure `restore_command` to fetch checksum-verified WAL, and set `recovery_target_time` plus `recovery_target_action='promote'`. Never recover in place over the source. Promotion at the target is deliberate: pausing and later resuming can replay the destructive WAL beyond the approved time.
4. Start PostgreSQL and confirm recovery promotes exactly at the requested target. Record the replay LSN/timestamp and prove the server is no longer in recovery before permitting connections.
5. Run migrations in verification-only mode, tenant-count checks, append-only ledger continuity checks, authority-role/grant checks, and application read smokes.
6. Incident commander approves cutover. Create a final snapshot, rotate application credentials, repoint traffic, and re-enable writes gradually.
7. Preserve the failed source and recovery evidence until the post-incident review closes.

## Drill and acceptance

Run a quarterly PITR drill into an isolated account. Inject a sentinel row, record its commit time, delete it, recover to just before deletion, and prove the sentinel exists while a later control row does not. The drill passes only when RPO/RTO objectives, WAL continuity, tenant isolation, role separation, ledger checks, and application reads all pass. A plan without a successful dated drill is not a production proof.

## Drill log

| Date | Host | Result | Evidence |
| --- | --- | --- | --- |
| 2026-09-15 | founder workstation, operating cluster `/opt/homebrew/var/postgresql@16` | **not run**. Measured source configuration: `wal_level=replica`, `archive_mode=off`, so no WAL archive exists and point-in-time recovery is impossible from this cluster today; only a base-backup restore could be drilled. The database is 4.7 GB and a restore into an isolated cluster needs roughly 10 GB; the host had 5.9 GiB free. | `docs/company-os/REVIEW_CLOSURE_LEDGER_2026-09-15.md` (F-003) |
| 2026-09-16 | founder workstation, throwaway `initdb` cluster (38 MiB) on port 5498 → isolated cluster on port 5499 | **tooling proof, not the operating-cluster drill.** `company-os-postgres-wal-archiving.sh enable` + restart turned archiving on; `company-os-postgres-pitr-drill.sh` took a verified base backup, injected and deleted the sentinel, recovered to the target (`recovery stopping before commit of transaction 749`) and passed 12/12 acceptance checks in 1 s. At that point the operating cluster still ran `archive_mode=off`, was 7.3 GB, and the host had 8.8 GiB free. | session scratchpad only; the run was discarded with the throwaway cluster |
| 2026-09-17 | Arnauds-MacBook-Air.local, source `/opt/homebrew/var/postgresql@16` → isolated cluster on port 5499 | **pass**. Base backup 7331 MiB in 53s, verified; recovered to `2026-09-17 00:39:52.925202+00` in 7s, verified read-only in 9s (objective 3600s); archive lag 1s (objective 300s); sentinel present, control absent, 14 / 14 checks passed | `docs/company-os/evidence/pitr-drill-2026-09-17/` (drill.json, transcript, backup label + manifest digest); raw run `runs/pitr-drill/20260917T003844Z/` |

The 2026-09-17 row is the first passing drill of the operating cluster. What
it proves: archiving, base-backup integrity, recovery to a second-precise
target, ledger/role/application parity, and a 9 s verified read-only recovery
on this workstation. What it does not prove: off-host durability (the archive
is a local directory), the write-cutover half of the RTO (step 6 was not
exercised), or recovery on a second host. Repeat the drill quarterly and after
any change to the archive target; the pre-2026-09-17 blockers were
`archive_mode=off` and about 11 GB of free disk (1.2 × the data directory
+ 2 GiB), both now handled by the tooling below.

## Tooling

Both commands are registered in `config/company-os-command-registry.v1.json`
and never restart or recover in place over a cluster that other sessions share.

- `bash scripts/company-os-postgres-wal-archiving.sh status | enable | prune --base BACKUP_DIR`
  writes `archive_mode=on`, an idempotent checksum-verified atomic
  `archive_command` into `HSM_PG_WAL_ARCHIVE` (default `~/.hsmii/pg-wal-archive`)
  and `archive_timeout=300` through `ALTER SYSTEM`, then prints the restart
  command; `status` reports `pending_restart` until the operator restarts.
  A local directory is drill evidence, not off-host durability; the
  production `archive_command` must target immutable object storage.
  On a workstation the archive can grow by up to one 16 MiB segment every
  five minutes of activity: run `prune --base` against the newest verified base
  backup (its `backup_label`) on a schedule.
- `bash scripts/company-os-postgres-pitr-drill.sh [--port 5499] [--keep-restore]`
  runs the sentinel-row drill above into `runs/pitr-drill/<ts>/`: archiver
  probe, `pg_basebackup` + `pg_verifybackup`, sentinel commit, deletion,
  `recovery_target_time` one second after the sentinel, promotion on an
  isolated port, then sentinel-present / control-absent, ledger-count bounds,
  role parity, an application read smoke as the app role, and RTO/RPO
  objectives. It writes `drill.json` (`hsm.postgres_pitr_drill.v1`),
  `transcript.log`, the backup label and manifest, and a ready-to-paste
  drill-log row; exit status is 0 only when every check passed. It refuses
  to start when archiving is off, a restart is pending, the port answers,
  or free disk is below the requirement.
