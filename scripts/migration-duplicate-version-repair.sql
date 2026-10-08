-- Re-key _sqlx_migrations rows for migrations removed as byte-identical
-- duplicates. Run once per database that may have applied a removed copy,
-- BEFORE starting a binary built from the commit that removed it.
--
--   psql "$MIGRATION_URL" -v ON_ERROR_STOP=1 -f scripts/migration-duplicate-version-repair.sql
--
-- Each rewrite matches on version AND checksum (SHA-384 of the file bytes, as
-- sqlx computes it), so a row is moved only when it records exactly the body
-- that the surviving file carries. Running it again is a no-op. A database
-- with both versions recorded is refused rather than guessed at.
--
-- Pairs (removed version -> surviving version):
--   20260808120000 run_fork_workspace_promotions -> 20260808130000
--     checksum 910e930680ff72cf20be36e89d9b75e5039b9faa84406a39b200684ca6fac38df263b805fd274e744c0c8b20daf510c7
--   20261003020000 human_authority_runtime_boundary -> 20261001030000
--     checksum 8b35c1e71c2a5aba3fc12475dd01c52fda3f5bd35dc05e008add19354bb12b9da683086fd61b099f56e0466e75b4ccde

BEGIN;
-- The ledger is owned by the migration owner role; the migrator runs under it.
SET LOCAL ROLE hsm_company_migration_owner;

DO $$
DECLARE
  pair RECORD;
  moved INT;
BEGIN
  IF to_regclass('public._sqlx_migrations') IS NULL THEN
    RAISE NOTICE 'no _sqlx_migrations table: nothing applied, nothing to repair';
    RETURN;
  END IF;

  FOR pair IN
    SELECT * FROM (VALUES
      (20260808120000::BIGINT, 20260808130000::BIGINT,
        decode('910e930680ff72cf20be36e89d9b75e5039b9faa84406a39b200684ca6fac38df263b805fd274e744c0c8b20daf510c7', 'hex')),
      (20261003020000::BIGINT, 20261001030000::BIGINT,
        decode('8b35c1e71c2a5aba3fc12475dd01c52fda3f5bd35dc05e008add19354bb12b9da683086fd61b099f56e0466e75b4ccde', 'hex'))
    ) AS p(removed_version, kept_version, body_checksum)
  LOOP
    -- Both recorded means the body was applied twice, which the removed copy
    -- could not have produced on a healthy database. Stop and let a human look.
    IF EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = pair.kept_version)
       AND EXISTS (SELECT 1 FROM _sqlx_migrations
                   WHERE version = pair.removed_version AND checksum = pair.body_checksum) THEN
      RAISE EXCEPTION 'version % and % are both recorded; repair by hand', pair.removed_version, pair.kept_version;
    END IF;

    UPDATE _sqlx_migrations
       SET version = pair.kept_version
     WHERE version = pair.removed_version
       AND checksum = pair.body_checksum;
    GET DIAGNOSTICS moved = ROW_COUNT;
    RAISE NOTICE 'version % -> %: % row(s) re-keyed', pair.removed_version, pair.kept_version, moved;
  END LOOP;
END $$;

COMMIT;
