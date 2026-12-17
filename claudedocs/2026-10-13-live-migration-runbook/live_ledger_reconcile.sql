-- Reconcile the operating DB's sqlx ledger with origin/main before main's binary migrates it.
--
-- State on 2026-10-13: the private desktop lane applied two migrations that are
-- not on origin/main:
--   20261013010000 desktop_agent_assignment_scope  (main uses 20261013010000 for company_erasure_outbox)
--   20261013110000 desktop_ui_state_recovery       (created the tables of main's 20261005020000 and
--                                                   20261011010000, and verified their exact shape)
-- main's provenance guard refuses to serve a DB with either row, and main's
-- 20261005020000/20261011010000 would fail with "relation already exists".
--
-- This script, in one transaction:
--   1. asserts the exact expected ledger state (checksums), else aborts;
--   2. removes the two lane rows, so main's 20261013010000 (erasure outbox) applies normally
--      and 20261013020100 (forward desktop assignment scope) restates the desktop authority;
--   3. records main's 20261005020000 and 20261011010000 as applied, because their tables
--      already exist with the shape the recovery migration verified;
--   4. revokes the active zeron-desktop company_os:assignments delegation, which main's
--      20261007150000 CHECK (tasks-only) would otherwise reject. The desktop app re-exchanges
--      after the upgrade and 20261013020100 allows the scope again.
-- Run with the desktop app and hsm_console stopped.
\set ON_ERROR_STOP on
BEGIN;

DO $$
DECLARE
    n int;
BEGIN
    SELECT count(*) INTO n FROM _sqlx_migrations
     WHERE (version = 20261013010000 AND encode(checksum,'hex') LIKE '04bf2488944be01a0835%')
        OR (version = 20261013110000 AND encode(checksum,'hex') LIKE '8724a29ea57bcc4b0193%');
    IF n <> 2 THEN RAISE EXCEPTION 'unexpected lane rows (found %), aborting', n; END IF;
    IF EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version IN (20261005020000, 20261011010000)) THEN
        RAISE EXCEPTION '20261005020000/20261011010000 already recorded, aborting';
    END IF;
    IF to_regclass('public.company_surface_input_state') IS NULL
       OR to_regclass('public.company_operational_refresh_attempts') IS NULL THEN
        RAISE EXCEPTION 'recovered tables missing, aborting';
    END IF;
    IF to_regclass('public.company_erasure_outbox') IS NOT NULL THEN
        RAISE EXCEPTION 'company_erasure_outbox already exists, aborting';
    END IF;
END $$;

DELETE FROM _sqlx_migrations WHERE version IN (20261013010000, 20261013110000);

INSERT INTO _sqlx_migrations (version, description, installed_on, success, checksum, execution_time)
VALUES
    (20261005020000, ' company surface input state', now(), true,
     decode('e415cbb2b6c6f3bd5f29f8035099428f3c7c563139bc523538e2a4d2eed105ed2e38549171dbd87c8d3becac1df7fbd0','hex'), 0),
    (20261011010000, ' operational refresh attempts', now(), true,
     decode('f5e54baae1c6c8d7ca80482140e3512df3bc408320efac9a6f0f6fd5acffdf23bc4be5621320f4fc76f123809eedc109','hex'), 0);

UPDATE public.company_delegations
   SET status = 'revoked', revoked_at = clock_timestamp()
 WHERE metadata->>'grant_source' = 'human_desktop_agent'
   AND action_scope = 'company_os:assignments'
   AND status = 'active';

SELECT version, description FROM _sqlx_migrations WHERE version >= 20261005020000 ORDER BY version DESC LIMIT 4;
COMMIT;
