-- Let authenticated runtime authority writes carry complete command identity.
--
-- `company_authority_trusted_setting` already verifies the signed caller
-- binding before it accepts the event actor.  It historically still treated
-- causation/correlation/idempotency as migration-owner-only settings, though,
-- so a runtime authority transition reached the command-envelope trigger with
-- NULL provenance and never received a cross-ledger binding.  These three
-- values are command identity, not authority: permit them only after the same
-- signed caller context has been verified.  Legacy rows and unbound callers
-- remain unchanged, and no historical backfill is attempted.

CREATE OR REPLACE FUNCTION public.company_authority_trusted_setting(
    p_name TEXT
) RETURNS TEXT
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    trusted BOOLEAN := FALSE;
    bound_setting BOOLEAN := p_name IN (
        'hsm.authority_event_actor',
        'hsm.event_causation_id',
        'hsm.event_correlation_id',
        'hsm.event_idempotency_key'
    );
    bound_hash TEXT;
    bound_actor TEXT;
    bound_signature TEXT;
    bound_id UUID;
    bound_company UUID;
    bound_xid TEXT;
    secret UUID;
    expected_signature TEXT;
BEGIN
    IF bound_setting THEN
        bound_hash := NULLIF(current_setting('hsm.authority_bound_token_hash', TRUE), '');
        IF bound_hash IS NOT NULL THEN
            bound_actor := NULLIF(current_setting('hsm.authority_bound_actor', TRUE), '');
            bound_signature := NULLIF(current_setting('hsm.authority_bound_signature', TRUE), '');
            bound_company := public.app_current_company_id();
            bound_xid := pg_current_xact_id()::TEXT;
            IF bound_hash !~ '^[0-9a-f]{64}$'
               OR bound_actor IS NULL
               OR bound_signature IS NULL
               OR bound_company IS NULL THEN
                RAISE EXCEPTION 'malformed bound authority credential context'
                    USING ERRCODE = 'insufficient_privilege';
            END IF;
            SELECT token.principal_id
              INTO bound_id
              FROM public.company_principal_tokens AS token
             WHERE token.company_id = bound_company
               AND token.token_hash = bound_hash
             LIMIT 1;
            IF bound_id IS NULL THEN
                RAISE EXCEPTION 'bound authority credential identity is unavailable'
                    USING ERRCODE = 'insufficient_privilege';
            END IF;
            SELECT signing_secret INTO STRICT secret
              FROM public.company_tenant_context_guard
             WHERE singleton;
            expected_signature := encode(sha256(convert_to(
                secret::TEXT || E'\x1f' || bound_company::TEXT || E'\x1f' ||
                bound_hash || E'\x1f' || bound_id::TEXT || E'\x1f' ||
                bound_xid || E'\x1f' || pg_backend_pid()::TEXT,
                'UTF8'
            )), 'hex');
            IF bound_signature IS DISTINCT FROM expected_signature THEN
                RAISE EXCEPTION 'authority caller context signature is invalid'
                    USING ERRCODE = 'insufficient_privilege';
            END IF;
            IF p_name = 'hsm.authority_event_actor' THEN
                RETURN bound_actor;
            END IF;
            RETURN NULLIF(current_setting(p_name, TRUE), '');
        END IF;
    END IF;

    SELECT COALESCE(r.rolsuper, FALSE)
           OR (
               EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
               AND pg_has_role(session_user, 'hsm_admin', 'MEMBER')
           )
           OR (
               EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_migration_owner')
               AND pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
           )
      INTO trusted
      FROM pg_roles AS r
     WHERE r.rolname = session_user;
    IF NOT trusted THEN
        RETURN NULL;
    END IF;
    RETURN NULLIF(current_setting(p_name, TRUE), '');
EXCEPTION WHEN OTHERS THEN
    IF bound_setting AND bound_hash IS NOT NULL THEN
        RAISE;
    END IF;
    RETURN NULL;
END
$$;

COMMENT ON FUNCTION public.company_authority_trusted_setting(TEXT) IS
    'Accepts authority actor plus command identity only from a verified signed caller binding; unbound command settings remain admin/migration-only.';
