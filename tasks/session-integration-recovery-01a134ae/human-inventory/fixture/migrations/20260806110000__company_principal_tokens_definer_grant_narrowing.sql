-- hsm-7pr8 slice 2: move company_principal_tokens writes behind SECURITY
-- DEFINER routines and revoke the runtime role's direct INSERT/UPDATE/DELETE.
--
-- company_principal_tokens is the table that decides WHO a request is. With
-- direct DML the runtime credential could mint a token for any principal in
-- plain SQL, so every application-layer identity check sat above an
-- unconstrained write. The routines below enforce in SQL what the handlers
-- already promise:
--   * a token is only issued for an identity that is active in the same company
--   * rotation preserves the rotated token's identity — the caller cannot
--     rotate token A into a token that authenticates as principal B
--   * rows only ever move from 'active' to 'revoked'
-- After this migration the runtime role keeps SELECT (which is all an incoming
-- token needs to authenticate) and EXECUTE on the three routines below.

CREATE OR REPLACE FUNCTION company_principal_token_issue(
    p_company_id UUID,
    p_principal TEXT,
    p_token_hash TEXT,
    p_expires_hours BIGINT,
    p_created_by TEXT,
    p_principal_kind TEXT,
    p_principal_id UUID
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF p_expires_hours IS NOT NULL
       AND (p_expires_hours < 1 OR p_expires_hours > 2160) THEN
        RAISE EXCEPTION
            'company_principal_token_issue: expires_hours must be between 1 and 2160, got %',
            p_expires_hours
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT (
        (p_principal_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM company_agents a
             WHERE a.id = p_principal_id AND a.company_id = p_company_id
               AND a.status = 'active'))
        OR
        (p_principal_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM agent_bindings b
             WHERE b.id = p_principal_id AND b.company_id = p_company_id
               AND b.status = 'active'))
    ) THEN
        RAISE EXCEPTION
            'company_principal_token_issue: principal must be an active identity of this company'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    INSERT INTO company_principal_tokens
        (company_id, principal, token_hash, expires_at, created_by,
         principal_kind, principal_id)
    VALUES (p_company_id, p_principal, p_token_hash,
            CASE WHEN p_expires_hours IS NULL THEN NULL
                 ELSE now() + (p_expires_hours * interval '1 hour') END,
            p_created_by, p_principal_kind, p_principal_id)
    RETURNING company_principal_tokens.id, company_principal_tokens.expires_at::text;
END $$;

CREATE OR REPLACE FUNCTION company_principal_token_revoke(
    p_company_id UUID,
    p_token_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE affected BIGINT;
BEGIN
    UPDATE company_principal_tokens
       SET status = 'revoked',
           revoked_at = now(),
           revoked_by = p_revoked_by,
           revocation_reason = coalesce(p_reason, 'revoked via lifecycle API')
     WHERE company_id = p_company_id
       AND id = p_token_id
       AND status = 'active';
    GET DIAGNOSTICS affected = ROW_COUNT;
    RETURN affected;
END $$;

-- Rotation reads the rotated row itself rather than trusting caller-supplied
-- identity columns, so a caller holding only EXECUTE cannot rotate one
-- principal's token into a token that authenticates as a different principal.
CREATE OR REPLACE FUNCTION company_principal_token_rotate(
    p_company_id UUID,
    p_token_id UUID,
    p_new_token_hash TEXT,
    p_actor TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    v_principal TEXT;
    v_kind TEXT;
    v_identity UUID;
    v_expires TIMESTAMPTZ;
BEGIN
    SELECT t.principal, t.principal_kind, t.principal_id, t.expires_at
      INTO v_principal, v_kind, v_identity, v_expires
      FROM company_principal_tokens t
     WHERE t.company_id = p_company_id
       AND t.id = p_token_id
       AND t.status = 'active'
       AND (t.expires_at IS NULL OR t.expires_at > now())
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION
            'company_principal_token_rotate: active principal token not found'
            USING ERRCODE = 'no_data_found';
    END IF;

    UPDATE company_principal_tokens
       SET status = 'revoked',
           revoked_at = now(),
           revoked_by = p_actor,
           revocation_reason = 'rotated'
     WHERE company_id = p_company_id AND company_principal_tokens.id = p_token_id;

    RETURN QUERY
    INSERT INTO company_principal_tokens
        (company_id, principal, token_hash, expires_at, created_by,
         principal_kind, principal_id, rotated_from)
    VALUES (p_company_id, v_principal, p_new_token_hash, v_expires, p_actor,
            v_kind, v_identity, p_token_id)
    RETURNING company_principal_tokens.id, company_principal_tokens.expires_at::text;
END $$;

REVOKE ALL ON FUNCTION company_principal_token_issue(UUID,TEXT,TEXT,BIGINT,TEXT,TEXT,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_principal_token_revoke(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_principal_token_rotate(UUID,UUID,TEXT,TEXT) FROM PUBLIC;

DO $do$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        RETURN;
    END IF;
    REVOKE INSERT, UPDATE, DELETE ON public.company_principal_tokens FROM hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_principal_token_issue(UUID,TEXT,TEXT,BIGINT,TEXT,TEXT,UUID) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_principal_token_revoke(UUID,UUID,TEXT,TEXT) TO hsm_company_runtime;
    GRANT EXECUTE ON FUNCTION public.company_principal_token_rotate(UUID,UUID,TEXT,TEXT) TO hsm_company_runtime;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_executor') THEN
        REVOKE INSERT, UPDATE, DELETE ON public.company_principal_tokens FROM hsm_company_executor;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        REVOKE INSERT, UPDATE, DELETE ON public.company_principal_tokens FROM hsm_company_reconciler;
    END IF;
END $do$;
