-- Close the last authority boundary left by the pre-event-sourcing lifecycle
-- routines.  Those routines are SECURITY DEFINER and already validate the
-- requested company on every successful write, but a no-op call could still
-- inspect another tenant's affected-row behavior when the signed context was
-- absent or pointed elsewhere.  Keep each original implementation intact
-- under a private name and put the tenant assertion at the public entry point.
--
-- This migration also makes authority lifecycle states terminal.  A revoked
-- or expired token/delegation is history, not a value that can be resurrected
-- by a direct privileged UPDATE.  Projection repair explicitly opts into the
-- rebuild GUC and remains able to restore the replayed terminal snapshot.

ALTER FUNCTION public.company_principal_token_issue(
    UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID
) RENAME TO company_principal_token_issue_legacy_v18;
ALTER FUNCTION public.company_principal_token_revoke(
    UUID, UUID, TEXT, TEXT
) RENAME TO company_principal_token_revoke_legacy_v18;
ALTER FUNCTION public.company_principal_token_rotate(
    UUID, UUID, TEXT, TEXT
) RENAME TO company_principal_token_rotate_legacy_v18;
ALTER FUNCTION public.company_delegation_expire_sweep(UUID)
    RENAME TO company_delegation_expire_sweep_legacy_v18;
ALTER FUNCTION public.company_delegation_grant(
    UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN
) RENAME TO company_delegation_grant_legacy_v18;
ALTER FUNCTION public.company_delegation_bootstrap_seed(
    UUID, TEXT, UUID, TEXT[], JSONB
) RENAME TO company_delegation_bootstrap_seed_legacy_v18;
ALTER FUNCTION public.company_delegation_revoke(
    UUID, UUID, TEXT, TEXT
) RENAME TO company_delegation_revoke_legacy_v18;
ALTER FUNCTION public.company_active_delegation(
    UUID, TEXT, TEXT, BOOLEAN
) RENAME TO company_active_delegation_legacy_v18;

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
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, p_principal, p_token_hash, p_expires_hours,
        p_created_by, p_principal_kind, p_principal_id
    );
END
$$;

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
    RETURN QUERY
    SELECT * FROM public.company_principal_token_rotate_legacy_v18(
        p_company_id, p_token_id, p_new_token_hash, p_actor
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_expire_sweep(
    p_company_id UUID
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN public.company_delegation_expire_sweep_legacy_v18(p_company_id);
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
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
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
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN public.company_delegation_bootstrap_seed_legacy_v18(
        p_company_id, p_owner, p_owner_id, p_scopes, p_metadata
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
    RETURN public.company_delegation_revoke_legacy_v18(
        p_company_id, p_delegation_id, p_revoked_by, p_reason
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_delegation(
    p_company_id UUID,
    p_actor TEXT,
    p_scope TEXT,
    p_lock BOOLEAN
) RETURNS TABLE(
    id UUID,
    grantor TEXT,
    action_scope TEXT,
    expires_at TEXT
)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT * FROM public.company_active_delegation_legacy_v18(
        p_company_id, p_actor, p_scope, p_lock
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_delegation_lock(
    p_company_id UUID,
    p_actor TEXT,
    p_scope TEXT
) RETURNS TABLE(
    id UUID,
    grantor TEXT,
    action_scope TEXT,
    expires_at TEXT
)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT * FROM public.company_active_delegation(
        p_company_id, p_actor, p_scope, TRUE
    );
END
$$;

-- Trigger-owned state machines are kept in the newest migration so the
-- projection cannot bypass the lifecycle rule by calling the table directly.
CREATE OR REPLACE FUNCTION public.company_principal_token_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('principal_token') THEN
        RETURN NEW;
    END IF;
    IF OLD.status <> 'active' AND NEW.status IS DISTINCT FROM OLD.status THEN
        RAISE EXCEPTION 'principal-token terminal status cannot be changed from %', OLD.status
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.principal_kind IS DISTINCT FROM OLD.principal_kind
       OR NEW.principal_id IS DISTINCT FROM OLD.principal_id
       OR NEW.token_hash IS DISTINCT FROM OLD.token_hash
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.rotated_from IS DISTINCT FROM OLD.rotated_from
       THEN
        RAISE EXCEPTION 'principal-token identity and credential escrow are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_authority_append_transition(
        'principal_token', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(OLD)),
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(NEW)));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('delegation') THEN
        RETURN NEW;
    END IF;
    IF OLD.status <> 'active' AND NEW.status IS DISTINCT FROM OLD.status THEN
        RAISE EXCEPTION 'delegation terminal status cannot be changed from %', OLD.status
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.grantor IS DISTINCT FROM OLD.grantor
       OR NEW.grantee IS DISTINCT FROM OLD.grantee
       OR NEW.grantor_kind IS DISTINCT FROM OLD.grantor_kind
       OR NEW.grantor_id IS DISTINCT FROM OLD.grantor_id
       OR NEW.grantee_kind IS DISTINCT FROM OLD.grantee_kind
       OR NEW.grantee_id IS DISTINCT FROM OLD.grantee_id
       OR NEW.parent_delegation_id IS DISTINCT FROM OLD.parent_delegation_id
       OR NEW.depth IS DISTINCT FROM OLD.depth
       OR NEW.redelegable IS DISTINCT FROM OLD.redelegable
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'delegation identity and lineage are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_authority_append_transition(
        'delegation', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)),
        public.company_authority_snapshot_from_row('delegation', to_jsonb(NEW)));
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_token_issue(
    UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_revoke(UUID, UUID, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_rotate(UUID, UUID, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_expire_sweep(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_grant(
    UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_bootstrap_seed(
    UUID, TEXT, UUID, TEXT[], JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_revoke(UUID, UUID, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_active_delegation(UUID, TEXT, TEXT, BOOLEAN) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_issue_legacy_v18(
    UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_revoke_legacy_v18(
    UUID, UUID, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_rotate_legacy_v18(
    UUID, UUID, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_expire_sweep_legacy_v18(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_grant_legacy_v18(
    UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_bootstrap_seed_legacy_v18(
    UUID, TEXT, UUID, TEXT[], JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_revoke_legacy_v18(
    UUID, UUID, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_active_delegation_legacy_v18(
    UUID, TEXT, TEXT, BOOLEAN
) FROM PUBLIC;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_principal_token_issue(
            UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID
        ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_revoke(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_principal_token_rotate(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_expire_sweep(UUID)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_grant(
            UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN
        ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_bootstrap_seed(
            UUID, TEXT, UUID, TEXT[], JSONB
        ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_revoke(UUID, UUID, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_active_delegation(UUID, TEXT, TEXT, BOOLEAN)
            TO hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_principal_token_issue_legacy_v18(
            UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_principal_token_revoke_legacy_v18(
            UUID, UUID, TEXT, TEXT
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_principal_token_rotate_legacy_v18(
            UUID, UUID, TEXT, TEXT
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_expire_sweep_legacy_v18(UUID)
            FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_grant_legacy_v18(
            UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_bootstrap_seed_legacy_v18(
            UUID, TEXT, UUID, TEXT[], JSONB
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_delegation_revoke_legacy_v18(
            UUID, UUID, TEXT, TEXT
        ) FROM hsm_company_runtime;
        REVOKE ALL ON FUNCTION public.company_active_delegation_legacy_v18(
            UUID, TEXT, TEXT, BOOLEAN
        ) FROM hsm_company_runtime;
    END IF;
END
$do$;

COMMENT ON FUNCTION public.company_principal_token_issue(UUID, TEXT, TEXT, BIGINT, TEXT, TEXT, UUID) IS
    'Tenant-bound authority token issue wrapper; implementation is retained under a private legacy name.';
COMMENT ON FUNCTION public.company_delegation_grant(UUID, TEXT, TEXT, TEXT, BIGINT, JSONB, TEXT, UUID, TEXT, UUID, UUID, BOOLEAN) IS
    'Tenant-bound authority delegation grant wrapper; implementation is retained under a private legacy name.';

-- Runtime authentication should never need SELECT on the bearer hash column.
-- This narrow discovery function returns only the identity envelope needed by
-- the admission layer and lets the definer-owned authentication routine remain
-- the only SQL path that compares credential hashes.
CREATE OR REPLACE FUNCTION public.company_find_active_principal_token(
    p_token_hash TEXT
) RETURNS TABLE(
    company_id UUID,
    token_id UUID,
    principal TEXT,
    principal_kind TEXT,
    principal_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    bound_company_id UUID := public.app_current_company_id();
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_readonly', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION 'runtime capability required to resolve principal token'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RETURN;
    END IF;
    RETURN QUERY
    SELECT token.company_id, token.id, token.principal,
           token.principal_kind, token.principal_id
      FROM public.company_principal_tokens AS token
     WHERE token.token_hash = p_token_hash
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (bound_company_id IS NULL OR token.company_id = bound_company_id)
       AND (
           (token.principal_kind = 'company_agent' AND EXISTS (
               SELECT 1 FROM public.company_agents AS agent
                WHERE agent.company_id = token.company_id
                  AND agent.id = token.principal_id
                  AND agent.name = token.principal
                  AND agent.status = 'active'
           ))
           OR (token.principal_kind = 'agent_binding' AND EXISTS (
               SELECT 1 FROM public.agent_bindings AS binding
                WHERE binding.company_id = token.company_id
                  AND binding.id = token.principal_id
                  AND binding.label = token.principal
                  AND binding.status = 'active'
           ))
       )
     ORDER BY token.company_id, token.id
     LIMIT 2;
END
$$;

REVOKE ALL ON FUNCTION public.company_find_active_principal_token(TEXT) FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_find_active_principal_token(TEXT)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_find_active_principal_token(TEXT)
            TO hsm_company_readonly;
    END IF;
END
$do$;

-- Keep the live projection useful for tenant-scoped status/identity reads but
-- remove bearer-hash visibility from all service roles.  SECURITY DEFINER
-- authentication and the discovery function above retain the escrow boundary.
REVOKE SELECT ON public.company_principal_tokens
    FROM hsm_company_runtime, hsm_company_executor,
         hsm_company_reconciler, hsm_company_readonly;
GRANT SELECT (
    id, company_id, principal, status, expires_at, created_by, last_used_at,
    created_at, principal_kind, principal_id, revoked_at, revoked_by,
    revocation_reason, rotated_from
) ON public.company_principal_tokens
    TO hsm_company_runtime, hsm_company_executor,
       hsm_company_reconciler, hsm_company_readonly;

COMMENT ON FUNCTION public.company_find_active_principal_token(TEXT) IS
    'Safe principal-token discovery: returns tenant/identity metadata only; credential hashes remain definer-owned.';

-- The row-lock helpers are part of the same authority surface.  They are
-- intentionally SECURITY DEFINER because service roles may lock a row without
-- UPDATE privilege, so bind their tenant before taking any lock or returning
-- an affected-row signal.
CREATE OR REPLACE FUNCTION public.company_claim_principal_lock(
    p_company_id UUID,
    p_token_id UUID,
    p_principal_id UUID,
    p_actor TEXT
) RETURNS TABLE(
    principal_id UUID,
    capabilities TEXT,
    adapter_config JSONB,
    budget_monthly_cents INTEGER
)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT token.principal_id,
           agent.capabilities,
           agent.adapter_config,
           agent.budget_monthly_cents
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.principal_id = p_principal_id
       AND token.principal_kind = 'company_agent'
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND agent.status = 'active'
       AND agent.name = p_actor
       FOR SHARE OF token, agent;
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_agent_lock(
    p_company_id UUID,
    p_token_id UUID,
    p_actor TEXT
) RETURNS UUID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE resolved UUID;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT token.principal_id INTO resolved
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.principal_kind = 'company_agent'
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND agent.status = 'active'
       AND agent.name = p_actor
       FOR SHARE OF token, agent;
    RETURN resolved;
END
$$;

CREATE OR REPLACE FUNCTION public.company_selection_author_lock(
    p_company_id UUID,
    p_token_id UUID
) RETURNS TABLE(
    principal_token_id UUID,
    principal_kind TEXT,
    principal_id UUID
)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT token.id, token.principal_kind, token.principal_id
      FROM public.company_principal_tokens token
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND token.principal_kind IN ('company_agent', 'agent_binding')
       AND token.principal_id IS NOT NULL
       FOR SHARE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_lock_for_rotation(
    p_company_id UUID,
    p_token_id UUID
) RETURNS TEXT
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE resolved TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT token.principal INTO resolved
      FROM public.company_principal_tokens token
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > now())
       FOR UPDATE;
    RETURN resolved;
END
$$;
