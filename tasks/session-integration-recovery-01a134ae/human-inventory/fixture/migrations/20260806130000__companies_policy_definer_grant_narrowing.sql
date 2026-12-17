-- hsm-7pr8 slice 3: stop the runtime role writing companies.metadata directly.
--
-- metadata->work_package_policy is where `enforce_delegation` and
-- `require_principal_token` live, so a direct UPDATE on this column switches
-- tenant-wide delegation enforcement off — the documented opt-out from the
-- tbh.1 fail-closed flip. Anything holding the runtime credential could
-- perform it in plain SQL, which bounded that flip from below.
--
-- The narrowing here is column-level rather than table-level on purpose. Only
-- `metadata` carries authority; the other ten columns carry ordinary product
-- data (context_markdown from paperclip_import, slug/display_name and friends
-- from company creation). Revoking UPDATE wholesale would break those for no
-- security gain, so the runtime keeps UPDATE on every column except metadata
-- and reaches metadata only through the routines below.

CREATE OR REPLACE FUNCTION company_work_package_policy_set(
    p_company_id UUID,
    p_actor_id UUID,
    p_enforce_delegation BOOLEAN,
    p_require_principal_token BOOLEAN
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE updated JSONB;
BEGIN
    IF p_enforce_delegation IS NULL AND p_require_principal_token IS NULL THEN
        RAISE EXCEPTION
            'company_work_package_policy_set: at least one policy field required'
            USING ERRCODE = 'check_violation';
    END IF;
    -- The acting principal must itself be an active owner/admin of this
    -- company. The handler checks this too; enforcing it here means the check
    -- survives a caller that reaches the database by another route.
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_actor_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) IN ('owner','admin')
    ) THEN
        RAISE EXCEPTION
            'company_work_package_policy_set: active owner/admin principal required for policy changes'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    UPDATE companies
       SET metadata = jsonb_set(
             COALESCE(metadata, '{}'::jsonb),
             '{work_package_policy}',
             COALESCE(metadata->'work_package_policy', '{}'::jsonb)
               || jsonb_strip_nulls(jsonb_build_object(
                    'enforce_delegation', p_enforce_delegation,
                    'require_principal_token', p_require_principal_token)),
             true)
     WHERE id = p_company_id
    RETURNING metadata->'work_package_policy' INTO updated;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company_work_package_policy_set: unknown company %', p_company_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN COALESCE(updated, '{}'::jsonb);
END $$;

-- Company-creation bootstrap. Can only turn the two controls ON, so a replayed
-- or forged bootstrap cannot be used to weaken an established tenant.
CREATE OR REPLACE FUNCTION company_work_package_policy_bootstrap(
    p_company_id UUID,
    p_owner_id UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_owner_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) = 'owner'
    ) THEN
        RAISE EXCEPTION
            'company_work_package_policy_bootstrap: seed target must be the company''s active owner agent'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    UPDATE companies
       SET metadata = jsonb_set(
             COALESCE(metadata, '{}'::jsonb),
             '{work_package_policy}',
             COALESCE(metadata->'work_package_policy', '{}'::jsonb)
               || jsonb_build_object('require_principal_token', true,
                                     'enforce_delegation', true),
             true)
     WHERE id = p_company_id;
END $$;

REVOKE ALL ON FUNCTION company_work_package_policy_set(UUID,UUID,BOOLEAN,BOOLEAN) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_work_package_policy_bootstrap(UUID,UUID) FROM PUBLIC;

DO $do$
DECLARE
    col RECORD;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        RETURN;
    END IF;
    -- Drop table-wide UPDATE, then hand back every column except metadata.
    REVOKE UPDATE ON public.companies FROM hsm_company_runtime;
    FOR col IN
        SELECT column_name FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'companies'
           AND column_name <> 'metadata'
    LOOP
        EXECUTE format('GRANT UPDATE (%I) ON public.companies TO hsm_company_runtime',
                       col.column_name);
    END LOOP;
    GRANT EXECUTE ON FUNCTION public.company_work_package_policy_set(UUID,UUID,BOOLEAN,BOOLEAN) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_work_package_policy_bootstrap(UUID,UUID) TO hsm_company_runtime;
END $do$;
