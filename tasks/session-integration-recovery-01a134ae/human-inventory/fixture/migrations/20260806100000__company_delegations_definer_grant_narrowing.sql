-- hsm-7pr8 slice 1: move company_delegations writes behind SECURITY DEFINER
-- routines and revoke the runtime role's direct INSERT/UPDATE/DELETE.
--
-- company_delegations is one of the four tables the authorization model is
-- DEFINED by: anything holding the runtime credential could grant itself any
-- scope in plain SQL, bypassing every application-layer admission check. The
-- routines below enforce in SQL what the handlers already promise:
--   * only an active owner/admin company agent may grant, and never scope '*'
--   * the grantee must hold an active immutable registry identity
--   * bootstrap seeding may only self-grant to the company's active owner
--   * existing rows only ever move to 'expired' or 'revoked'
-- After this migration the runtime role keeps SELECT and EXECUTE only.

CREATE OR REPLACE FUNCTION company_delegation_expire_sweep(p_company_id UUID)
RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE affected BIGINT;
BEGIN
    UPDATE company_delegations
       SET status = 'expired'
     WHERE company_id = p_company_id
       AND status = 'active'
       AND expires_at <= clock_timestamp();
    GET DIAGNOSTICS affected = ROW_COUNT;
    RETURN affected;
END $$;

CREATE OR REPLACE FUNCTION company_delegation_grant(
    p_company_id UUID,
    p_grantor TEXT,
    p_grantee TEXT,
    p_scope TEXT,
    p_expires_hours BIGINT,
    p_metadata JSONB,
    p_grantor_kind TEXT,
    p_grantor_id UUID,
    p_grantee_kind TEXT,
    p_grantee_id UUID
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF p_scope IS NULL OR p_scope = '*' THEN
        RAISE EXCEPTION
            'company_delegation_grant: global platform authority is never grantable through a tenant delegation'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_expires_hours IS NULL OR p_expires_hours < 1 OR p_expires_hours > 2160 THEN
        RAISE EXCEPTION
            'company_delegation_grant: expires_hours must be between 1 and 2160, got %',
            coalesce(p_expires_hours::text, '<null>')
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_grantor_kind IS DISTINCT FROM 'company_agent' OR NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_grantor_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) IN ('owner','admin')
    ) THEN
        RAISE EXCEPTION
            'company_delegation_grant: grantor must be an active owner/admin company agent'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT (
        (p_grantee_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM company_agents g
             WHERE g.id = p_grantee_id AND g.company_id = p_company_id
               AND g.status = 'active'))
        OR
        (p_grantee_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM agent_bindings b
             WHERE b.id = p_grantee_id AND b.company_id = p_company_id
               AND b.status = 'active'))
    ) THEN
        RAISE EXCEPTION
            'company_delegation_grant: grantee must resolve to an active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF EXISTS (
        SELECT 1 FROM company_delegations d
         WHERE d.company_id = p_company_id
           AND d.grantee_kind = p_grantee_kind
           AND d.grantee_id = p_grantee_id
           AND d.action_scope = p_scope
           AND d.status = 'active'
           AND d.expires_at > now()
    ) THEN
        RAISE EXCEPTION
            'company_delegation_grant: an active delegation already covers this grantee and scope'
            USING ERRCODE = 'unique_violation';
    END IF;
    RETURN QUERY
    INSERT INTO company_delegations
        (company_id, grantor, grantee, action_scope, expires_at, metadata,
         grantor_kind, grantor_id, grantee_kind, grantee_id)
    VALUES (p_company_id, p_grantor, p_grantee, p_scope,
            now() + (p_expires_hours * interval '1 hour'),
            coalesce(p_metadata, '{}'::jsonb),
            p_grantor_kind, p_grantor_id, p_grantee_kind, p_grantee_id)
    RETURNING company_delegations.id, company_delegations.expires_at::text;
END $$;

CREATE OR REPLACE FUNCTION company_delegation_bootstrap_seed(
    p_company_id UUID,
    p_owner TEXT,
    p_owner_id UUID,
    p_scopes TEXT[],
    p_metadata JSONB
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE affected BIGINT;
BEGIN
    IF p_scopes IS NULL OR array_length(p_scopes, 1) IS NULL THEN
        RETURN 0;
    END IF;
    IF EXISTS (SELECT 1 FROM unnest(p_scopes) AS s(scope)
                WHERE s.scope IS NULL OR s.scope = '*') THEN
        RAISE EXCEPTION
            'company_delegation_bootstrap_seed: global platform authority is never seedable'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_owner_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) = 'owner'
    ) THEN
        RAISE EXCEPTION
            'company_delegation_bootstrap_seed: seed target must be the company''s active owner agent'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    INSERT INTO company_delegations
        (company_id, grantor, grantee, action_scope, expires_at, metadata,
         grantor_kind, grantor_id, grantee_kind, grantee_id)
    SELECT p_company_id, p_owner, p_owner, s.scope,
           now() + interval '720 hours',
           coalesce(p_metadata, '{}'::jsonb),
           'company_agent', p_owner_id, 'company_agent', p_owner_id
      FROM unnest(p_scopes) AS s(scope)
     WHERE NOT EXISTS (
        SELECT 1 FROM company_delegations d
         WHERE d.company_id = p_company_id
           AND d.grantee_kind = 'company_agent'
           AND d.grantee_id = p_owner_id
           AND d.action_scope = s.scope
           AND d.status = 'active'
           AND d.expires_at > clock_timestamp());
    GET DIAGNOSTICS affected = ROW_COUNT;
    RETURN affected;
END $$;

CREATE OR REPLACE FUNCTION company_delegation_revoke(
    p_company_id UUID,
    p_delegation_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE affected BIGINT;
BEGIN
    UPDATE company_delegations
       SET status = 'revoked',
           revoked_at = now(),
           revoked_by = p_revoked_by,
           revocation_reason = coalesce(p_reason, 'revoked via lifecycle API')
     WHERE company_id = p_company_id
       AND id = p_delegation_id
       AND status = 'active';
    GET DIAGNOSTICS affected = ROW_COUNT;
    RETURN affected;
END $$;

REVOKE ALL ON FUNCTION company_delegation_expire_sweep(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_delegation_grant(UUID,TEXT,TEXT,TEXT,BIGINT,JSONB,TEXT,UUID,TEXT,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_delegation_bootstrap_seed(UUID,TEXT,UUID,TEXT[],JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_delegation_revoke(UUID,UUID,TEXT,TEXT) FROM PUBLIC;

DO $do$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        RETURN;
    END IF;
    REVOKE INSERT, UPDATE, DELETE ON public.company_delegations FROM hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_delegation_expire_sweep(UUID) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_delegation_grant(UUID,TEXT,TEXT,TEXT,BIGINT,JSONB,TEXT,UUID,TEXT,UUID) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_delegation_bootstrap_seed(UUID,TEXT,UUID,TEXT[],JSONB) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_delegation_revoke(UUID,UUID,TEXT,TEXT) TO hsm_company_runtime;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_executor') THEN
        REVOKE INSERT, UPDATE, DELETE ON public.company_delegations FROM hsm_company_executor;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        REVOKE INSERT, UPDATE, DELETE ON public.company_delegations FROM hsm_company_reconciler;
    END IF;
END $do$;
