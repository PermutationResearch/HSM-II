-- Lifecycle APIs persist the caller-supplied actor in both the projection and
-- the canonical authority snapshot.  Tenant binding alone does not make that
-- envelope trustworthy: without this check a caller with EXECUTE could stamp
-- an arbitrary identity (or an empty value) into revocation/rotation history.
--
-- This is intentionally a narrow registry check, not cryptographic caller
-- authentication.  The runtime still needs a signed principal context to
-- prove that the session owns the identity it names.  Until that context is
-- available, require the actor to resolve to exactly one active identity in
-- this company and fail closed for ambiguous labels.

CREATE OR REPLACE FUNCTION public.company_authority_active_actor_exists(
    p_company_id UUID,
    p_actor TEXT
) RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT p_actor IS NOT NULL
       AND btrim(p_actor) <> ''
       AND (
           (SELECT count(*)
              FROM public.company_agents AS agent
             WHERE agent.company_id = p_company_id
               AND agent.name = p_actor
               AND agent.status = 'active')
         +
           (SELECT count(*)
              FROM public.agent_bindings AS binding
             WHERE binding.company_id = p_company_id
               AND binding.label = p_actor
               AND binding.status = 'active')
       ) = 1
$$;

REVOKE ALL ON FUNCTION public.company_authority_active_actor_exists(UUID, TEXT)
    FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_principal_token_revoke(
    p_company_id UUID,
    p_token_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF NOT public.company_authority_active_actor_exists(p_company_id, p_revoked_by) THEN
        RAISE EXCEPTION 'lifecycle actor must resolve to one active identity in this company'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN public.company_principal_token_revoke_legacy_v18(
        p_company_id, p_token_id, p_revoked_by, p_reason
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_rotate(
    p_company_id UUID,
    p_token_id UUID,
    p_new_token_hash TEXT,
    p_actor TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF NOT public.company_authority_active_actor_exists(p_company_id, p_actor) THEN
        RAISE EXCEPTION 'lifecycle actor must resolve to one active identity in this company'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_rotate_legacy_v18(
        p_company_id, p_token_id, p_new_token_hash, p_actor
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_revoke(
    p_company_id UUID,
    p_delegation_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF NOT public.company_authority_active_actor_exists(p_company_id, p_revoked_by) THEN
        RAISE EXCEPTION 'lifecycle actor must resolve to one active identity in this company'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN public.company_delegation_revoke_legacy_v18(
        p_company_id, p_delegation_id, p_revoked_by, p_reason
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_token_revoke(UUID, UUID, TEXT, TEXT)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_rotate(UUID, UUID, TEXT, TEXT)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_revoke(UUID, UUID, TEXT, TEXT)
    FROM PUBLIC;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_principal_token_revoke(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_rotate(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_revoke(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
    END IF;
END
$do$;

COMMENT ON FUNCTION public.company_authority_active_actor_exists(UUID, TEXT) IS
    'Narrow lifecycle audit guard: actor must match exactly one active same-company registry identity; caller ownership remains a signed-context concern.';
