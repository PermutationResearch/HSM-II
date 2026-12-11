-- Bind authority lifecycle writes to the credential that authenticated the
-- caller.  The existing wrappers validate tenant and registry identity, but a
-- runtime session could still invoke them with an arbitrary active actor
-- label.  These wrappers accept the one-way SHA-256 token hash already used by
-- the authentication boundary and never persist it in the authority ledger.

CREATE OR REPLACE FUNCTION public.company_authority_bind_actor(
    p_company_id UUID,
    p_actor TEXT,
    p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    resolved_id UUID;
    resolved_actor TEXT;
    secret UUID;
    xid TEXT;
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION 'runtime capability required to bind authority caller'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF public.app_current_company_id() IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
    IF p_actor IS NULL OR btrim(p_actor) = ''
       OR p_token_hash IS NULL
       OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'a valid principal credential is required for authority mutation'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- The token hash is compared only inside this SECURITY DEFINER routine.
    -- The display name comes from the immutable registry id, so a stale or
    -- caller-supplied label cannot become the event author.
    SELECT token.principal_id,
           CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
           END
      INTO resolved_id, resolved_actor
      FROM public.company_principal_tokens AS token
      LEFT JOIN public.company_agents AS agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
       AND agent.status = 'active'
       AND token.principal_kind = 'company_agent'
      LEFT JOIN public.agent_bindings AS binding
        ON binding.company_id = token.company_id
       AND binding.id = token.principal_id
       AND binding.status = 'active'
       AND token.principal_kind = 'agent_binding'
     WHERE token.company_id = p_company_id
       AND token.token_hash = p_token_hash
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (
           (token.principal_kind = 'company_agent' AND agent.name = p_actor)
           OR (token.principal_kind = 'agent_binding' AND binding.label = p_actor)
       )
     LIMIT 1;
    IF resolved_id IS NULL OR resolved_actor IS NULL THEN
        RAISE EXCEPTION 'authority caller credential does not authenticate the supplied actor'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    SELECT signing_secret INTO STRICT secret
      FROM public.company_tenant_context_guard
     WHERE singleton;
    xid := pg_current_xact_id()::TEXT;
    -- The GUCs are caller-readable/writable, so the event trigger also checks
    -- this owner-only marker.  It binds tenant, credential, immutable identity,
    -- transaction and backend exactly like the signed tenant context.
    PERFORM set_config('hsm.authority_bound_token_hash', p_token_hash, TRUE);
    PERFORM set_config('hsm.authority_bound_actor', resolved_actor, TRUE);
    PERFORM set_config(
        'hsm.authority_bound_signature',
        encode(sha256(convert_to(
            secret::TEXT || E'\x1f' || p_company_id::TEXT || E'\x1f' ||
            p_token_hash || E'\x1f' || resolved_id::TEXT || E'\x1f' ||
            xid || E'\x1f' || pg_backend_pid()::TEXT,
            'UTF8'
        )), 'hex'),
        TRUE
    );
    RETURN resolved_id;
END
$$;

REVOKE ALL ON FUNCTION public.company_authority_bind_actor(UUID, TEXT, TEXT)
    FROM PUBLIC;

-- Make the existing authority event helper consume the verified context.  A
-- malformed bound context fails closed; absent context remains reserved for
-- migration baselines and the first-owner bootstrap path.
CREATE OR REPLACE FUNCTION public.company_authority_trusted_setting(
    p_name TEXT
) RETURNS TEXT
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    trusted BOOLEAN := FALSE;
    bound_hash TEXT;
    bound_actor TEXT;
    bound_signature TEXT;
    bound_id UUID;
    bound_company UUID;
    bound_xid TEXT;
    secret UUID;
    expected_signature TEXT;
BEGIN
    IF p_name = 'hsm.authority_event_actor' THEN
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
            RETURN bound_actor;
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
    IF p_name = 'hsm.authority_event_actor' AND bound_hash IS NOT NULL THEN
        RAISE;
    END IF;
    RETURN NULL;
END
$$;

-- Authenticated issue/grant paths.  They repeat the immutable identity checks
-- through the existing wrappers and add only the caller proof before the
-- legacy write executes.
CREATE OR REPLACE FUNCTION public.company_principal_token_issue_authenticated(
    p_company_id UUID,
    p_principal TEXT,
    p_token_hash TEXT,
    p_expires_hours BIGINT,
    p_created_by TEXT,
    p_principal_kind TEXT,
    p_principal_id UUID,
    p_caller_token_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_created_by, p_caller_token_hash
    );
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_principal_kind, p_principal_id, p_principal
    ) THEN
        RAISE EXCEPTION 'principal display does not match the active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, p_principal, p_token_hash, p_expires_hours,
        p_created_by, p_principal_kind, p_principal_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_grant_authenticated(
    p_company_id           UUID,
    p_grantor              TEXT,
    p_grantee              TEXT,
    p_scope                TEXT,
    p_expires_hours        BIGINT,
    p_metadata             JSONB,
    p_grantor_kind         TEXT,
    p_grantor_id           UUID,
    p_grantee_kind         TEXT,
    p_grantee_id           UUID,
    p_parent_delegation_id UUID,
    p_redelegable          BOOLEAN,
    p_caller_token_hash    TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_grantor, p_caller_token_hash
    );
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_grantor_kind, p_grantor_id, p_grantor
    ) OR NOT public.company_authority_identity_display_matches(
        p_company_id, p_grantee_kind, p_grantee_id, p_grantee
    ) THEN
        RAISE EXCEPTION 'delegation display does not match an active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_delegation_grant_legacy_v18(
        p_company_id, p_grantor, p_grantee, p_scope, p_expires_hours,
        p_metadata, p_grantor_kind, p_grantor_id, p_grantee_kind,
        p_grantee_id, p_parent_delegation_id, p_redelegable
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_revoke_authenticated(
    p_company_id UUID,
    p_token_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT,
    p_caller_token_hash TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_revoked_by, p_caller_token_hash
    );
    RETURN public.company_principal_token_revoke_legacy_v18(
        p_company_id, p_token_id, p_revoked_by, p_reason
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_rotate_authenticated(
    p_company_id UUID,
    p_token_id UUID,
    p_new_token_hash TEXT,
    p_actor TEXT,
    p_caller_token_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_actor, p_caller_token_hash
    );
    RETURN QUERY
    SELECT * FROM public.company_principal_token_rotate_legacy_v18(
        p_company_id, p_token_id, p_new_token_hash, p_actor
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_revoke_authenticated(
    p_company_id UUID,
    p_delegation_id UUID,
    p_revoked_by TEXT,
    p_reason TEXT,
    p_caller_token_hash TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_revoked_by, p_caller_token_hash
    );
    RETURN public.company_delegation_revoke_legacy_v18(
        p_company_id, p_delegation_id, p_revoked_by, p_reason
    );
END
$$;

-- The old runtime-facing mutators remain available to the explicit first-owner
-- recovery path only.  Normal issue/grant/revoke/rotate calls must present the
-- authenticated wrappers above; direct SQL with only an actor label is denied.
CREATE OR REPLACE FUNCTION public.company_principal_token_issue(
    p_company_id UUID,
    p_principal TEXT,
    p_token_hash TEXT,
    p_expires_hours BIGINT,
    p_created_by TEXT,
    p_principal_kind TEXT,
    p_principal_id UUID
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER') THEN
        IF EXISTS (
            SELECT 1
              FROM public.company_principal_tokens AS token
             WHERE token.company_id = p_company_id
               AND token.status = 'active'
               AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
        ) THEN
            RAISE EXCEPTION 'runtime authority issuance requires an authenticated caller context'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
        IF p_principal_kind IS DISTINCT FROM 'company_agent'
           OR NOT EXISTS (
               SELECT 1 FROM public.company_agents AS owner
                WHERE owner.company_id = p_company_id
                  AND owner.id = p_principal_id
                  AND owner.name = p_principal
                  AND owner.name = p_created_by
                  AND owner.status = 'active'
                  AND lower(owner.role) IN ('owner', 'admin')
           ) THEN
            RAISE EXCEPTION 'runtime recovery may only self-issue the first owner credential'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    END IF;
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_principal_kind, p_principal_id, p_principal
    ) THEN
        RAISE EXCEPTION 'principal display does not match the active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, p_principal, p_token_hash, p_expires_hours,
        p_created_by, p_principal_kind, p_principal_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_grant(
    p_company_id           UUID,
    p_grantor              TEXT,
    p_grantee              TEXT,
    p_scope                TEXT,
    p_expires_hours        BIGINT,
    p_metadata             JSONB,
    p_grantor_kind         TEXT,
    p_grantor_id           UUID,
    p_grantee_kind         TEXT,
    p_grantee_id           UUID,
    p_parent_delegation_id UUID DEFAULT NULL,
    p_redelegable          BOOLEAN DEFAULT false
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
       AND EXISTS (
           SELECT 1 FROM public.company_principal_tokens AS token
            WHERE token.company_id = p_company_id
              AND token.status = 'active'
              AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       ) THEN
        RAISE EXCEPTION 'runtime authority grants require an authenticated caller context'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_grantor_kind, p_grantor_id, p_grantor
    ) OR NOT public.company_authority_identity_display_matches(
        p_company_id, p_grantee_kind, p_grantee_id, p_grantee
    ) THEN
        RAISE EXCEPTION 'delegation display does not match an active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_delegation_grant_legacy_v18(
        p_company_id, p_grantor, p_grantee, p_scope, p_expires_hours,
        p_metadata, p_grantor_kind, p_grantor_id, p_grantee_kind,
        p_grantee_id, p_parent_delegation_id, p_redelegable
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_bootstrap_seed(
    p_company_id UUID,
    p_owner TEXT,
    p_owner_id UUID,
    p_scopes TEXT[],
    p_metadata JSONB
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
       AND EXISTS (
           SELECT 1 FROM public.company_principal_tokens AS token
            WHERE token.company_id = p_company_id
              AND token.status = 'active'
              AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       ) THEN
        RAISE EXCEPTION 'runtime delegation bootstrap is only available before first credential issuance'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN public.company_delegation_bootstrap_seed_legacy_v18(
        p_company_id, p_owner, p_owner_id, p_scopes, p_metadata
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_authority_bind_actor(UUID, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_issue_authenticated(UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_grant_authenticated(UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_rotate_authenticated(UUID, UUID, TEXT, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT) FROM PUBLIC;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_authority_bind_actor(UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_issue_authenticated(UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_grant_authenticated(UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_rotate_authenticated(UUID, UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_principal_token_revoke(UUID, UUID, TEXT, TEXT)
            FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_principal_token_rotate(UUID, UUID, TEXT, TEXT)
            FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_revoke(UUID, UUID, TEXT, TEXT)
            FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_grant(UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN)
            FROM hsm_company_runtime;
    END IF;
END
$do$;

COMMENT ON FUNCTION public.company_authority_bind_actor(UUID, TEXT, TEXT) IS
    'Verifies possession of an active principal token for the supplied actor and binds only its hash to the current transaction; authority history resolves the actor from the registry, never from caller text.';
