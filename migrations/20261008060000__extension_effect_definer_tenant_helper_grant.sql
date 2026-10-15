-- SECURITY DEFINER extension-effect helpers run as the migration owner and
-- therefore need the tenant helper directly. Keep the helper unavailable to
-- PUBLIC; existing explicit runtime-lane grants remain unchanged.
REVOKE ALL ON FUNCTION public.app_current_company_id() FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_migration_owner') THEN
        GRANT EXECUTE ON FUNCTION public.app_current_company_id() TO hsm_company_migration_owner;
        IF NOT has_function_privilege('hsm_company_migration_owner', 'public.app_current_company_id()', 'EXECUTE') THEN
            RAISE EXCEPTION 'migration owner must be able to execute app_current_company_id()';
        END IF;
    END IF;
    IF EXISTS (
        SELECT 1
          FROM pg_proc AS proc
          CROSS JOIN LATERAL aclexplode(
              COALESCE(proc.proacl, acldefault('f', proc.proowner))
          ) AS privilege
         WHERE proc.oid = 'public.app_current_company_id()'::regprocedure
           AND privilege.grantee = 0
           AND privilege.privilege_type = 'EXECUTE'
    ) THEN
        RAISE EXCEPTION 'PUBLIC must not execute app_current_company_id()';
    END IF;
END
$$;
