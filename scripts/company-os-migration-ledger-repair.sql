-- Company OS ledger repair for the duplicate migration files merged by PR #48.
--
-- Run it once against each database that already applied a removed copy. A fresh
-- database needs nothing. Runbook: docs/company-os/MIGRATION_DUPLICATE_REPAIR.md
--
--   (echo 'SET ROLE hsm_company_migration_owner;'; cat scripts/company-os-migration-ledger-repair.sql) \
--     | psql -v ON_ERROR_STOP=1 -1 -f - "$MIGRATION_DATABASE_URL"
--
-- Each block changes a ledger row only when that row's sha384 equals the surviving
-- file's bytes. Any unexpected state raises an exception, which aborts the whole
-- transaction (-1), so nothing is half-repaired.

DO $repair$
DECLARE
  stale_human boolean := EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 20261003020000);
  kept_human  boolean := EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 20261001030000);
  stale_run_fork boolean := EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 20260808120000 AND checksum = decode('910e930680ff72cf20be36e89d9b75e5039b9faa84406a39b200684ca6fac38df263b805fd274e744c0c8b20daf510c7','hex'));
  kept_run_fork  boolean := EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 20260808130000);
BEGIN
  -- 20261003020000 -> 20261001030000 (identical bytes, so the checksum is unchanged).
  IF stale_human AND kept_human THEN
    RAISE EXCEPTION 'both human-authority versions are recorded; stop and restore from backup';
  ELSIF stale_human THEN
    UPDATE _sqlx_migrations SET version = 20261001030000
     WHERE version = 20261003020000 AND checksum = decode('8b35c1e71c2a5aba3fc12475dd01c52fda3f5bd35dc05e008add19354bb12b9da683086fd61b099f56e0466e75b4ccde','hex');
    IF NOT FOUND THEN
      RAISE EXCEPTION 'row 20261003020000 has an unexpected checksum; stop and restore from backup';
    END IF;
  END IF;

  -- 20260808120000 (run-fork copy) -> 20260808130000. Leave a 120000 row that
  -- holds workflow_frames alone: its checksum does not match this check.
  IF stale_run_fork AND kept_run_fork THEN
    RAISE EXCEPTION 'both run-fork versions are recorded; stop and restore from backup';
  ELSIF stale_run_fork THEN
    UPDATE _sqlx_migrations SET version = 20260808130000 WHERE version = 20260808120000;
  END IF;
END
$repair$;
