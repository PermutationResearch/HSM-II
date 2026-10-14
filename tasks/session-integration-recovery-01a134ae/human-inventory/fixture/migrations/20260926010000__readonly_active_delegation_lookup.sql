-- Read-only Company OS endpoints authenticate a principal in a read-only
-- tenant transaction. Give that role only the nonlocking delegation lookup;
-- the four-argument authority function remains exclusive to the runtime role.
CREATE FUNCTION public.company_active_delegation_read(
    p_company_id UUID,
    p_actor TEXT,
    p_scope TEXT
) RETURNS TABLE(
    id UUID,
    grantor TEXT,
    action_scope TEXT,
    expires_at TEXT
)
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_active_delegation(
        p_company_id, p_actor, p_scope, false
    );
$$;

REVOKE ALL ON FUNCTION public.company_active_delegation_read(UUID, TEXT, TEXT)
    FROM PUBLIC;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_active_delegation_read(UUID, TEXT, TEXT)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_active_delegation_read(UUID, TEXT, TEXT)
            TO hsm_company_readonly;
    END IF;
END
$do$;

COMMENT ON FUNCTION public.company_active_delegation_read(UUID, TEXT, TEXT) IS
    'Tenant-checked, nonlocking active-delegation lookup for the Company OS read-only role.';
