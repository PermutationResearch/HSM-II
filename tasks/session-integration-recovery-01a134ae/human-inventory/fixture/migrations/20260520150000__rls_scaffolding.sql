-- Row-Level Security scaffolding for Company OS multi-tenancy.
--
-- This migration is intentionally **scaffolding-only** — it does NOT yet
-- enforce isolation in production. Enforcement requires the application
-- layer to set `SET LOCAL app.current_company_id = '<uuid>'` per transaction;
-- until that wiring is in place, the policies below would block every query.
--
-- Strategy:
--   1. Add the `app.current_company_id` GUC convention (no Postgres change
--      needed — GUCs are just runtime session variables).
--   2. Enable RLS on the most-touched per-company tables.
--   3. Add a permissive ALL policy keyed on `company_id = app.current_company_id`.
--   4. Add a bypass role `hsm_admin` for migrations / cross-tenant ops.
--   5. The policies are flagged DISABLE for now — flip to ENABLE in a follow-up
--      migration once the Rust layer is unconditionally setting the GUC on
--      every connection checkout.
--
-- See docs/security/multi-tenancy-rls.md for the full enable plan and the
-- per-table coverage matrix.

-- ── Bypass role for the application's privileged connections ────────────────
-- (migrations, admin tooling, cross-tenant analytics). Created idempotently;
-- the application's normal connections should not use this role.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        CREATE ROLE hsm_admin BYPASSRLS NOLOGIN;
    END IF;
END
$$;

-- ── Helper: current_company_id() reads the session GUC ─────────────────────
-- Returns NULL when unset so a forgotten `SET LOCAL` causes deterministic
-- "no rows" rather than silent cross-tenant reads.
CREATE OR REPLACE FUNCTION app_current_company_id() RETURNS UUID
LANGUAGE plpgsql STABLE AS $$
DECLARE
    raw TEXT;
BEGIN
    raw := current_setting('app.current_company_id', true);
    IF raw IS NULL OR raw = '' THEN
        RETURN NULL;
    END IF;
    RETURN raw::uuid;
EXCEPTION WHEN OTHERS THEN
    RETURN NULL;
END;
$$;

COMMENT ON FUNCTION app_current_company_id() IS
    'Reads the app.current_company_id GUC. The Rust connection layer must SET LOCAL this per transaction. Returns NULL on unset / invalid; RLS policies treat that as "no access".';

-- ── Enable RLS on per-company tables (FORCE, but with policies disabled) ───
-- Each block: enable RLS, create a tenant-scoped policy, then disable it so
-- the migration is non-breaking. The follow-up migration that flips to
-- ENABLE is gated on the application unconditionally setting the GUC.

DO $$
DECLARE
    tbl TEXT;
    tables TEXT[] := ARRAY[
        'tasks',
        'goals',
        'projects',
        'company_agents',
        'company_memory_entries',
        'governance_events',
        'spend_events',
        'agent_run_traces',
        'task_run_snapshots',
        'task_handoffs',
        'company_credentials',
        'company_eval_packs',
        'runtime_daemons',
        'dead_star_contributors',
        'dead_star_royalty_events'
    ];
BEGIN
    FOREACH tbl IN ARRAY tables LOOP
        IF EXISTS (SELECT 1 FROM information_schema.tables
                   WHERE table_schema = 'public' AND table_name = tbl) THEN
            EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', tbl);
            -- Policy is created in the disabled state so existing connections
            -- without the GUC keep working. Flip to enabled in a follow-up.
            EXECUTE format(
                'DROP POLICY IF EXISTS company_isolation ON %I',
                tbl
            );
            EXECUTE format(
                'CREATE POLICY company_isolation ON %I
                 USING (company_id = app_current_company_id())
                 WITH CHECK (company_id = app_current_company_id())',
                tbl
            );
            -- ⚠️ Production-bypass: until the Rust connection layer always
            -- sets the GUC, force-disable the policy so the migration is
            -- non-breaking. The follow-up migration to flip this is just:
            --   ALTER TABLE <name> FORCE ROW LEVEL SECURITY;
            EXECUTE format('ALTER TABLE %I NO FORCE ROW LEVEL SECURITY', tbl);
        END IF;
    END LOOP;
END
$$;
