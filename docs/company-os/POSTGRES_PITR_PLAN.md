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
