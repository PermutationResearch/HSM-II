-- Keep wildcard authority out of the tenant delegation projection.
--
-- The HTTP grant path rejects `*`, and the sub-delegation trigger rejects a
-- wildcard child, but a privileged direct INSERT/UPDATE of a root row could
-- still create one.  `company_active_delegation` intentionally treats `*` as
-- a wildcard match, so that projection row would grant every governed scope.
-- The database must enforce the same boundary for every writer, including
-- repair/import tooling that does not use the HTTP handler.

CREATE OR REPLACE FUNCTION public.company_delegation_scope_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.status = 'active' THEN
        IF NEW.action_scope IS NULL OR btrim(NEW.action_scope) = '' THEN
            RAISE EXCEPTION 'company_delegations: active scope must not be blank'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NEW.action_scope = '*' THEN
            RAISE EXCEPTION 'company_delegations: global authority cannot be issued through a tenant delegation'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    END IF;
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_delegation_scope_guard() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_delegations_scope_guard_trg
    ON public.company_delegations;
CREATE TRIGGER company_delegations_scope_guard_trg
    BEFORE INSERT OR UPDATE ON public.company_delegations
    FOR EACH ROW EXECUTE FUNCTION public.company_delegation_scope_guard();

COMMENT ON FUNCTION public.company_delegation_scope_guard() IS
    'Rejects blank or wildcard active delegation scopes at the projection boundary; tenant delegations cannot carry global platform authority.';
