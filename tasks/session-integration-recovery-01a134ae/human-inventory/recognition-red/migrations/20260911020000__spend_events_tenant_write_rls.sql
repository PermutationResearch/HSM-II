-- Phase the core-ledger RLS rollout at a proven caller seam. Runtime spend
-- writes already install signed transaction-local tenant context, while
-- analytics and reconciliation reads remain intentionally cross-tenant.

ALTER TABLE public.spend_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.spend_events NO FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS company_isolation ON public.spend_events;
DROP POLICY IF EXISTS spend_events_global_read ON public.spend_events;
DROP POLICY IF EXISTS spend_events_tenant_insert ON public.spend_events;

CREATE POLICY spend_events_global_read
ON public.spend_events
FOR SELECT
USING (true);

CREATE POLICY spend_events_tenant_insert
ON public.spend_events
FOR INSERT
TO hsm_company_runtime
WITH CHECK (company_id = public.app_current_company_id());

COMMENT ON POLICY spend_events_global_read ON public.spend_events IS
    'Preserves declared cross-tenant analytical reads; table grants still decide which lanes may SELECT.';
COMMENT ON POLICY spend_events_tenant_insert ON public.spend_events IS
    'Runtime inserts require signed transaction-local company context; migration-owner backfills retain owner bypass.';

DO $$
DECLARE
    rls_enabled BOOLEAN;
    rls_forced BOOLEAN;
BEGIN
    SELECT relrowsecurity, relforcerowsecurity
      INTO STRICT rls_enabled, rls_forced
      FROM pg_catalog.pg_class
     WHERE oid = 'public.spend_events'::regclass;
    IF NOT rls_enabled OR rls_forced THEN
        RAISE EXCEPTION
            'spend_events must enable RLS while retaining explicit migration-owner bypass'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM pg_catalog.pg_policy
         WHERE polrelid = 'public.spend_events'::regclass
           AND polname = 'spend_events_tenant_insert'
           AND polcmd = 'a'
    ) THEN
        RAISE EXCEPTION 'spend_events tenant INSERT policy was not installed'
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;
