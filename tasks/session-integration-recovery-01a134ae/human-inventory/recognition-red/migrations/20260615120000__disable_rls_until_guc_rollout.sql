-- Forward repair for the RLS scaffold migration.
--
-- 20260520150000__rls_scaffolding.sql created tenant-scoped policies and
-- enabled row-level security, but the Rust connection layer is still in staged
-- rollout for SET LOCAL app.current_company_id. ENABLE RLS is active for
-- non-owner roles even without FORCE, so leave the helper/policies in place
-- while explicitly disabling enforcement until the planned cutover migration.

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
        IF EXISTS (
            SELECT 1
            FROM information_schema.tables
            WHERE table_schema = 'public' AND table_name = tbl
        ) THEN
            EXECUTE format('ALTER TABLE %I NO FORCE ROW LEVEL SECURITY', tbl);
            EXECUTE format('ALTER TABLE %I DISABLE ROW LEVEL SECURITY', tbl);
        END IF;
    END LOOP;
END
$$;
