# Live DB migration runbook (2026-10-13)

Brings the operating database (`127.0.0.1:5432/hsm_company_os`) from its split
state onto origin/main plus the desktop authority work. Every step below was
rehearsed on a full restore of live (`rehearsal_live_20261013` on the 5499 test
cluster). The rehearsal ran the migrations with `psql` as
`hsm_company_migration_owner`, not through sqlx, so it did not write
`_sqlx_migrations` rows for them.

## Why live cannot just auto-migrate

1. The private desktop lane applied `20261013010000` (desktop_agent_assignment_scope).
   origin/main uses that version for `company_erasure_outbox`. It also applied
   `20261013110000` (desktop_ui_state_recovery), which is not on main.
   main's provenance guard refuses to serve a DB with unpublished applied rows.
2. `20261013110000` already created the tables of main's `20261005020000` and
   `20261011010000`, so those would fail with "relation already exists".
3. `20261013110000` cannot be published: it requires the table owner to be
   `hsm_company_migration_owner`. Fixture databases are owned by the superuser,
   and a fresh replay fails at it, so it would break every `#[sqlx::test]`.
4. Live has one active `company_os:assignments` desktop delegation. main's
   `20261007150000` CHECK (tasks-only) rejects it.
5. Seven append-only guard trigger functions on live are owned by `hsm`, a
   superuser created out of band. main's `20261013010200` re-creates them
   keeping their owner, and fails with "must be owner of function".

## Order

1. Land on origin/main: PRs #56 #57 #59 #60 (close #61), then
   `codex/session-integration-20261013` (87fe3570; conflicts only in
   `tasks/lessons.md`, carrying `20261013020000`, `20261013020100` (the forward
   desktop scope) and `20261013020300`), then cherry-pick `a6a0b375` and
   `62541642` from `zeron/desktop-integration-2026-10-13`. All 49 pending
   migrations must be on origin/main before step 4, or the provenance guard refuses.
2. Build `hsm_console` from that main with `CARGO_TARGET_DIR` on
   `/Volumes/HSMAuditBuildCache`. This needs at least 4 GiB free on `/`.
3. Quit the desktop app from its menu (not ⌘Q) and stop `hsm_console`.
4. As superuser, on 5432:
   - `psql -h 127.0.0.1 -p 5432 -d hsm_company_os -f live_ledger_reconcile.sql`
   - `psql -h 127.0.0.1 -p 5432 -d hsm_company_os -f live_guard_ownership.sql`
5. Start the new `hsm_console` with `HSM_COMPANY_OS_AUTO_MIGRATE=1`. It applies 49
   migrations. Remove `HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS` from the
   app's Info.plist `LSEnvironment`: nothing unpublished remains.
6. Run `psql ... -f probe_authority.sql`. Every row must be `t`.
7. Reinstall the desktop app (`scripts/install-company-os-desktop-app.sh --update`
   with `COMPANY_OS_CONSOLE_BINARY` and `COMPANY_OS_DESKTOP_BINARY` set
   explicitly), point `hsmii-home` at the main-based checkout, prebuild
   `crates/company-os-provider-evidence-cli` there, and run a two-turn chat smoke.
   The desktop re-exchanges its worker token and gets `company_os:assignments` back.

Rollback: `/Volumes/LaCie/hsm-pg-backups/live-20261013-pre-migrate.dir`
(pg_dump -Fd). Restore caveat below.

## Rehearsal evidence (5499)

- Fresh DB, origin/main plus the three 87fe3570 migrations: 543/543 applied,
  probe 10/10 true.
- Live clone: `live_ledger_reconcile.sql` OK (DELETE 2, INSERT 2, UPDATE 1).
  44 migrations applied, then the first run stopped at `20261013010200` with
  "must be owner" (finding 5). After `live_guard_ownership.sql`, the remaining 5
  applied, so all 49 ran. Probe 10/10 true. An UPDATE of the oldest memory row
  succeeds (#58 fix confirmed on live data).

## Separate finding: live backup does not restore cleanly

`pg_restore` of the live dump fails on `company_authority_events`: 28 rows
violate `company_authority_events_snapshot_normalized_chk`, under both Toronto
and UTC time zones, although live marks the constraint validated. The
normalize function was most likely redefined after those rows were written.
Restoring needs that constraint added `NOT VALID`. Also,
`company_authority_snapshot_timestamp_normalize` is marked parallel-safe but
contains an exception block: a parallel scan calling it errors with "cannot
start subtransactions during a parallel operation".
