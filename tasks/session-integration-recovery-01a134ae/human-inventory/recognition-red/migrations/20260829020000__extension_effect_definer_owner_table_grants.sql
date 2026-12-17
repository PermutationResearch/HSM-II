-- Extension-effect definer functions can reach the tables they govern.
--
-- WHAT WAS BROKEN. Eleven `SECURITY DEFINER` functions -- the
-- `company_*_extension_effect_*` family plus `company_review_lookup_governance_receipt`
-- -- are created owned by `hsm_company_migration_owner`, while every table in
-- `public` is owned by whichever role actually ran the migrations. When those two
-- roles differ, the definer executes as `hsm_company_migration_owner` and holds
-- *no* privilege on the tables it reads and locks, so
-- `company_extension_effect_authority_valid` fails its
-- `LOCK TABLE public.company_extension_kill_switches IN SHARE MODE` with SQLSTATE
-- 42501 and every extension-effect prepare/transition path refuses.
--
-- This is invisible wherever the migration runner happens to *be*
-- `hsm_company_migration_owner` (ownership then coincides), which is why it
-- reproduces only in freshly migrated databases -- `#[sqlx::test]` among them --
-- and not in a long-lived cluster provisioned under that role.
--
-- WHY GRANTS AND NOT `ALTER ... OWNER`. Re-owning either side would silently
-- change who may `ALTER`/`DROP` these objects, and the correct owner differs
-- between deployments. Granting the definer's owner exactly the table privileges
-- it already needs is additive, leaves every existing owner and grant intact, and
-- is a no-op in the deployments where the roles already coincide.
--
-- `LOCK TABLE ... IN SHARE MODE` requires one of INSERT/UPDATE/DELETE/TRUNCATE --
-- SELECT alone is not sufficient -- which is why the write privileges are granted
-- and not just read. See the sibling hazard recorded for
-- `SELECT ... FOR SHARE` when UPDATE was revoked.

DO $$
DECLARE
    target_table TEXT;
    definer_owner CONSTANT TEXT := 'hsm_company_migration_owner';
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = definer_owner) THEN
        RETURN;
    END IF;

    FOREACH target_table IN ARRAY ARRAY[
        'company_extension_capability_tokens',
        'company_extension_effect_events',
        'company_extension_effect_human_approvals',
        'company_extension_effect_operations',
        'company_extension_effect_policies',
        'company_extension_effect_policy_authorizations',
        'company_extension_effect_policy_challenges',
        'company_extension_kill_switches',
        'company_extension_tenant_rollouts',
        'company_extensions',
        'company_signing_keys',
        'company_webauthn_ceremonies',
        'company_webauthn_credentials',
        'governance_events_stored',
        'tasks'
    ]
    LOOP
        -- Skip anything absent so this stays safe on partial/older schemas.
        IF EXISTS (
            SELECT 1
              FROM pg_class c
              JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE n.nspname = 'public'
               AND c.relname = target_table
               AND c.relkind = 'r'
        ) THEN
            EXECUTE format(
                'GRANT SELECT, INSERT, UPDATE, DELETE ON public.%I TO %I',
                target_table, definer_owner
            );
        END IF;
    END LOOP;
END
$$;

-- Constraints are evaluated as the role doing the write, not as the constraint's
-- definer. `company_extension_capability_tokens` and
-- `company_extension_effect_operations` both carry CHECK constraints that call
-- `company_extension_token_grants_valid`, so a definer running as
-- `hsm_company_migration_owner` trips 42501 on INSERT even once it holds the
-- table privileges granted above. Grant EXECUTE on whatever those constraints
-- actually reference, discovered rather than hard-coded so a constraint added
-- later is covered too.

DO $$
DECLARE
    fn RECORD;
    definer_owner CONSTANT TEXT := 'hsm_company_migration_owner';
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = definer_owner) THEN
        RETURN;
    END IF;

    FOR fn IN
        WITH tbls(t) AS (VALUES
            ('company_extension_capability_tokens'),
            ('company_extension_effect_events'),
            ('company_extension_effect_human_approvals'),
            ('company_extension_effect_operations'),
            ('company_extension_effect_policies'),
            ('company_extension_effect_policy_authorizations'),
            ('company_extension_effect_policy_challenges'),
            ('company_extension_kill_switches'),
            ('company_extension_tenant_rollouts'),
            ('company_extensions'),
            ('company_signing_keys'),
            ('company_webauthn_ceremonies'),
            ('company_webauthn_credentials'),
            ('governance_events_stored'),
            ('tasks')
        ),
        defs AS (
            SELECT pg_get_constraintdef(c.oid) AS d
              FROM tbls
              JOIN pg_constraint c ON c.conrelid = to_regclass('public.' || tbls.t)
             WHERE to_regclass('public.' || tbls.t) IS NOT NULL
        )
        SELECT p.proname AS name,
               pg_get_function_identity_arguments(p.oid) AS args
          FROM pg_proc p
          JOIN pg_namespace n ON n.oid = p.pronamespace
         WHERE n.nspname = 'public'
           AND EXISTS (SELECT 1 FROM defs WHERE defs.d LIKE '%' || p.proname || '%')
           AND NOT has_function_privilege(definer_owner, p.oid, 'EXECUTE')
    LOOP
        EXECUTE format(
            'GRANT EXECUTE ON FUNCTION public.%I(%s) TO %I',
            fn.name, fn.args, definer_owner
        );
    END LOOP;
END
$$;
