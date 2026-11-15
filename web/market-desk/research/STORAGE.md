# Research storage operations

Live chats (including trash), evidence, saved runs, observations, source recordings and datasets are research history. Storage maintenance never expires or archives these live stores. SQLite remains the backend; there is no Pi Durable or Postgres migration.

## Backups and restore

The five-minute workspace monitor creates a full snapshot once per day. `research-backup.mjs` uses SQLite `VACUUM INTO`, copies evidence after its dependent stores, and includes spilled payloads, chat metadata and trash. Each snapshot is hashed, checked with SQLite integrity/row-count checks, restored to a temporary home, checked for direct and nested evidence references, and read through the application's chat/run code. Secrets and access tokens are excluded. A failed recheck invalidates its prior success marker.

Only successfully restored snapshots qualify for retention. UTC calendar retention keeps the latest snapshot on seven distinct days and one in each of four older weeks not represented by those days. Unknown, incomplete or older-inventory snapshots are held for review. Backup failure and recovery transitions post macOS notifications with dates and categories, never private log text.

## Separate external maintenance job

`install-research-storage.mjs install` installs `com.market-desk.research-storage`, every 15 minutes, independently of market sampling. Set `RESEARCH_BACKUP_CHAT_MEMORY` to the compatible deployed chat reader when installing. Logs go to `~/.market-desk/logs/storage.log` (capped with one rotated copy), and results also enter the monitor journal. Inspect with `node research/install-research-storage.mjs status`.

The private `~/.market-desk/research-storage-policy.json` names the approved destination under `offdevice`: `mountPath`, `volumeUUID`, `backingRoot`, `backingUUID`, and `folder`. For the existing AI History Vault, the mounted APFS image must be backed by the configured external USB volume. UUID and backing-image checks precede writes. An absent drive produces an alert; the job never creates a substitute directory on the Mac. No cloud service is involved. Encryption is not asserted by this configuration.

External copies use resumable partial directories. They become published snapshots only after complete hash checks and an application restore. They receive a full recheck at least weekly; intervening runs check their manifest, verification scope, file existence and sizes. A failed copy or restore preserves every local snapshot. After all eligible local snapshots have external verification, the Mac keeps two recent daily snapshots for quick recovery; the external drive keeps seven daily and four older weekly snapshots. Legacy partial inventories remain local until separately reviewed.

To restore, stop writers deliberately, choose a snapshot and run `node research/research-backup.mjs verify /absolute/snapshot/path` with the compatible chat reader environment. This command restores only to a disposable temporary folder. It does not overwrite live research. Inspect the result and preserve the current home before any manual replacement. The external snapshot carries the original manifest and complete file inventory; access tokens must be provisioned separately.

## Cold build archival

Once a day the storage job protects installed service paths, launcher dependencies, running processes, open files and three previous identified releases per release family. Older builds and inactive verified integration candidates are copied to `artifact-archives/` on the approved drive. Every file's bytes, mode and link target are checked against both the copy and the original. A portable `source.tar` is also extracted into a private temporary folder and checked against the same inventory. The pack is synced before publication and is the authoritative durable copy; `tree/` is a browseable copy that can be rebuilt from it. Only then is the local tree replaced by a symlink. Earlier v1 archives synced every file and directory separately. Even unidentified or uncommitted source is preserved. Archive receipts are in `research-artifact-archives.json`. Trees containing research SQLite files, chats or evidence blobs are excluded.

Cold build pointers require the external drive to be mounted. Active services and recent rollback builds stay local. Archives have no automatic deletion policy. A v2 manifest records the pack SHA-256 and the complete extracted inventory; `tar -xf source.tar -C <empty-recovery-folder>` restores its contents. Verification requires enough temporary Mac space for the build plus a 3 GB reserve, otherwise the source stays local. The storage job never touches Pinechart recordings or history-vault ingestion/catalog files.

## Telemetry and durability limits

`scripts/research-telemetry.sh prometheus` supplies native Prometheus retention of 30 days and 1 GB. Prometheus expires its own completed blocks; maintenance never unlinks a live WAL or database. The size limit is not a strict total-directory cap because the head/WAL and compaction need working space. A stopped Prometheus needs no restart.

Evidence spill writes flush a temporary file, rename it and sync its directories before SQLite commits the handle. Evidence SQLite uses FULL synchronization and enables macOS fullfsync. Failure-injection tests and SIGKILL drills cover publication/retry and committed read-back. These do not certify physical power-loss behavior or exactly-once remote calls. Interrupted turns remain explicitly interrupted and unfinished tasks are marked lost, rather than silently rerun.

Relevant checks: `research-store-backup`, `research-backup-retention`, `research-offdevice-backup`, `research-storage-manager`, `research-storage-alerts`, `research-artifact-retention`, `research-spill-durability`, and `research-crash-drill` under `web/market-desk/tests/`.
