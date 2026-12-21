-- Retention substitution renames the original tables and creates new views at
-- their public names.  The table ACLs follow the renamed base relations, but
-- the new views start with fresh ACLs.  Migration 20260801090000 restored the
-- runtime writer and read-only defaults, but omitted the explicit read lanes
-- used by the executor and background reconcilers.
--
-- `bead-correlation-reconciler` runs on hsm_company_reconciler and joins both
-- relations below.  Without these grants its supervised loop remains
-- permanently degraded with `permission denied for view agent_runs`.

GRANT SELECT ON agent_runs, governance_events
TO hsm_company_executor, hsm_company_reconciler, hsm_company_readonly;

-- The views invoke this cutoff under their caller.  Keep the policy table
-- private, but let each read lane evaluate the bounded scalar through its
-- migration-owner definition.  PUBLIC execution would turn that boundary
-- back into ambient authority, so remove it explicitly.
ALTER FUNCTION public.company_retention_cutoff(UUID, TEXT) SECURITY DEFINER;
REVOKE ALL ON FUNCTION public.company_retention_cutoff(UUID, TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_retention_cutoff(UUID, TEXT)
TO hsm_company_runtime, hsm_company_executor,
   hsm_company_reconciler, hsm_company_readonly;

-- Keep the role split mechanically checked.  These lanes regain only the
-- read authority carried by the pre-substitution tables; no mutation verb is
-- introduced on either retention-filtered view.
DO $retention_view_lane_grants$
DECLARE
    lane TEXT;
    relation TEXT;
BEGIN
    IF NOT (
        SELECT prosecdef
          FROM pg_proc
         WHERE oid = 'public.company_retention_cutoff(uuid,text)'::regprocedure
    ) THEN
        RAISE EXCEPTION 'company_retention_cutoff must execute as its constrained owner';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM pg_proc function
          CROSS JOIN LATERAL aclexplode(
              COALESCE(function.proacl, acldefault('f', function.proowner))
          ) privilege
         WHERE function.oid =
               'public.company_retention_cutoff(uuid,text)'::regprocedure
           AND privilege.grantee = 0
           AND privilege.privilege_type = 'EXECUTE'
    ) THEN
        RAISE EXCEPTION 'PUBLIC must not execute company_retention_cutoff';
    END IF;

    FOREACH lane IN ARRAY ARRAY[
        'hsm_company_executor',
        'hsm_company_reconciler',
        'hsm_company_readonly'
    ]
    LOOP
        IF NOT has_function_privilege(
            lane,
            'public.company_retention_cutoff(uuid,text)',
            'EXECUTE'
        ) THEN
            RAISE EXCEPTION '% must execute company_retention_cutoff', lane;
        END IF;
        IF has_table_privilege(
            lane,
            'public.company_retention_policies',
            'SELECT'
        ) THEN
            RAISE EXCEPTION
                '% must not read company_retention_policies directly', lane;
        END IF;
        FOREACH relation IN ARRAY ARRAY['agent_runs', 'governance_events']
        LOOP
            IF NOT has_table_privilege(lane, 'public.' || relation, 'SELECT') THEN
                RAISE EXCEPTION '% must retain SELECT on %', lane, relation;
            END IF;
            IF has_table_privilege(lane, 'public.' || relation, 'INSERT')
               OR has_table_privilege(lane, 'public.' || relation, 'UPDATE')
               OR has_table_privilege(lane, 'public.' || relation, 'DELETE') THEN
                RAISE EXCEPTION '% gained mutation authority on %', lane, relation;
            END IF;
        END LOOP;
    END LOOP;
END
$retention_view_lane_grants$;
