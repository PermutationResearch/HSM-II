-- The unattended scheduler scans tasks across companies before it has a
-- tenant transaction. The outbox ledger remains RLS-protected, so expose
-- only the boolean admission fact needed by that scheduler. Raw operation
-- and event rows stay unavailable to the runtime role.
CREATE OR REPLACE FUNCTION public.company_task_external_claims_settled(
    p_company_id UUID,
    p_task_id UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
SET row_security = off
AS $$
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'runtime capability required to inspect external claim settlement';
    END IF;

    RETURN EXISTS (
        SELECT 1 FROM public.tasks task
         WHERE task.company_id = p_company_id AND task.id = p_task_id
    ) AND NOT EXISTS (
        SELECT 1
          FROM public.bead_task_correlations correlation
         WHERE correlation.company_id = p_company_id
           AND correlation.task_id = p_task_id
           AND correlation.phase = 'linked'
           AND NOT EXISTS (
               SELECT 1
                 FROM public.company_bead_outbox_operations operation
                WHERE operation.company_id = correlation.company_id
                  AND operation.task_id = correlation.task_id
                  AND operation.bead_id = correlation.bead_id
                  AND operation.operation = 'claim'
                  AND operation.id = (
                      SELECT latest.id
                        FROM public.company_bead_outbox_operations latest
                       WHERE latest.company_id = correlation.company_id
                         AND latest.task_id = correlation.task_id
                         AND latest.bead_id = correlation.bead_id
                         AND latest.operation = 'claim'
                       ORDER BY latest.ledger_sequence DESC
                       LIMIT 1
                  )
                  AND operation.status = 'applied'
                  AND operation.external_observation->>'classification'
                      IN ('applied', 'lost_success')
                  AND operation.external_observation->>'external_status' = 'in_progress'
                  AND EXISTS (
                      SELECT 1
                        FROM public.company_bead_outbox_events event
                       WHERE event.operation_id = operation.id
                         AND event.kind IN ('applied', 'reconciled_applied')
                  )
           )
    );
END $$;

REVOKE ALL ON FUNCTION public.company_task_external_claims_settled(UUID, UUID)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_task_external_claims_settled(UUID, UUID)
    TO hsm_company_runtime;

-- SQLx test databases are migrated by their database owner while deployed
-- migrations run as the sealed ledger owner. Matching the protected table's
-- owner keeps the SECURITY DEFINER boundary correct in both environments.
DO $$
DECLARE
    ledger_owner NAME;
BEGIN
    SELECT role.rolname
      INTO STRICT ledger_owner
      FROM pg_catalog.pg_class relation
      JOIN pg_catalog.pg_roles role ON role.oid = relation.relowner
     WHERE relation.oid = 'public.company_bead_outbox_operations'::regclass;
    EXECUTE format(
        'ALTER FUNCTION public.company_task_external_claims_settled(UUID, UUID) OWNER TO %I',
        ledger_owner
    );
END $$;
