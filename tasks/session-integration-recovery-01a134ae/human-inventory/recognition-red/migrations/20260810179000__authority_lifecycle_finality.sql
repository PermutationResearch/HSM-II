-- Final authority-boundary repairs after the initial event-sourcing cutover.
--
-- The token/delegation rows are replay caches.  Active rows may receive a
-- lifecycle transition (and that transition is appended to the canonical
-- authority stream), but a terminal row is a historical fact: its status,
-- expiry and revocation evidence must not be rewritten in place.  Identity
-- display names remain refreshable while active because registry renames are
-- deliberately projection updates, not credential changes.

CREATE OR REPLACE FUNCTION public.company_authority_identity_display_matches(
    p_company_id UUID,
    p_identity_kind TEXT,
    p_identity_id UUID,
    p_display TEXT
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT CASE p_identity_kind
        WHEN 'company_agent' THEN EXISTS (
            SELECT 1
              FROM public.company_agents AS agent
             WHERE agent.company_id = p_company_id
               AND agent.id = p_identity_id
               AND agent.status = 'active'
               AND agent.name = p_display
        )
        WHEN 'agent_binding' THEN EXISTS (
            SELECT 1
              FROM public.agent_bindings AS binding
             WHERE binding.company_id = p_company_id
               AND binding.id = p_identity_id
               AND binding.status = 'active'
               AND binding.label = p_display
        )
        ELSE FALSE
    END
$$;

REVOKE ALL ON FUNCTION public.company_authority_identity_display_matches(UUID, TEXT, UUID, TEXT)
    FROM PUBLIC;

-- Keep the lifecycle entry points bound to the immutable registry IDs and
-- reject an inconsistent caller-supplied display envelope before the legacy
-- implementation can create a projection row.  The legacy implementation is
-- still used for its established policy checks and return shape.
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
SET search_path = pg_catalog, public AS $$
BEGIN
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
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, 'company_agent', p_owner_id, p_owner
    ) THEN
        RAISE EXCEPTION 'bootstrap owner display does not match the active owner identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN public.company_delegation_bootstrap_seed_legacy_v18(
        p_company_id, p_owner, p_owner_id, p_scopes, p_metadata
    );
END
$$;

-- Resolve a presented hash by immutable identity, not by the mutable display
-- cache.  Authentication refreshes `principal` after a registry rename; the
-- admission/precheck path must therefore remain usable before that refresh.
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
    SELECT token.company_id,
           token.id,
           CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
           END,
           token.principal_kind,
           token.principal_id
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
     WHERE token.token_hash = p_token_hash
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (bound_company_id IS NULL OR token.company_id = bound_company_id)
       AND ((token.principal_kind = 'company_agent' AND agent.id IS NOT NULL)
            OR (token.principal_kind = 'agent_binding' AND binding.id IS NOT NULL))
     ORDER BY token.company_id, token.id
     LIMIT 2;
END
$$;

-- The canonical stream owns terminal evidence.  Active display-name refreshes
-- and usage stamps remain valid, but once a row leaves `active` no projection
-- field may be rewritten outside replay repair.  The one exception is the
-- internal SET NULL action of the legacy rotated_from foreign key: the parent
-- has already been physically removed, and the preceding event's
-- from_snapshot retains the lineage evidence.
CREATE OR REPLACE FUNCTION public.company_principal_token_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE fk_lineage_null BOOLEAN := FALSE;
BEGIN
    IF public.company_projection_rebuild_authorized('principal_token') THEN
        RETURN NEW;
    END IF;
    IF OLD.status <> 'active' AND (
        NEW.principal IS DISTINCT FROM OLD.principal
        OR NEW.status IS DISTINCT FROM OLD.status
        OR NEW.expires_at IS DISTINCT FROM OLD.expires_at
        OR NEW.last_used_at IS DISTINCT FROM OLD.last_used_at
        OR NEW.revoked_at IS DISTINCT FROM OLD.revoked_at
        OR NEW.revoked_by IS DISTINCT FROM OLD.revoked_by
        OR NEW.revocation_reason IS DISTINCT FROM OLD.revocation_reason
    ) THEN
        RAISE EXCEPTION 'principal-token terminal projection is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.rotated_from IS NULL
       AND OLD.rotated_from IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.company_principal_tokens AS parent
            WHERE parent.id = OLD.rotated_from
       )
       AND pg_trigger_depth() > 1 THEN
        fk_lineage_null := TRUE;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.principal_kind IS DISTINCT FROM OLD.principal_kind
       OR NEW.principal_id IS DISTINCT FROM OLD.principal_id
       OR NEW.token_hash IS DISTINCT FROM OLD.token_hash
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR (NEW.rotated_from IS DISTINCT FROM OLD.rotated_from AND NOT fk_lineage_null)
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
    IF OLD.status <> 'active' AND (
        NEW.status IS DISTINCT FROM OLD.status
        OR NEW.action_scope IS DISTINCT FROM OLD.action_scope
        OR NEW.expires_at IS DISTINCT FROM OLD.expires_at
        OR NEW.metadata IS DISTINCT FROM OLD.metadata
        OR NEW.revoked_at IS DISTINCT FROM OLD.revoked_at
        OR NEW.revoked_by IS DISTINCT FROM OLD.revoked_by
        OR NEW.revocation_reason IS DISTINCT FROM OLD.revocation_reason
    ) THEN
        RAISE EXCEPTION 'delegation terminal projection is immutable'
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

REVOKE ALL ON FUNCTION public.company_authority_identity_display_matches(UUID, TEXT, UUID, TEXT)
    FROM PUBLIC;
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

COMMENT ON FUNCTION public.company_find_active_principal_token(TEXT) IS
    'Safe principal-token discovery by immutable identity; returns the current display name and never exposes token_hash.';

-- Lifecycle handlers use this lock result to compare the authenticated actor
-- with the token owner. Return the live registry name so a rename does not
-- leave a valid token stranded behind its old projection display value.
CREATE OR REPLACE FUNCTION public.company_principal_token_lock_for_rotation(
    p_company_id UUID,
    p_token_id UUID
) RETURNS TEXT
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE resolved TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
           END
      INTO resolved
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
       AND token.id = p_token_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND ((token.principal_kind = 'company_agent' AND agent.id IS NOT NULL)
            OR (token.principal_kind = 'agent_binding' AND binding.id IS NOT NULL))
       FOR UPDATE OF token;
    RETURN resolved;
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_token_lock_for_rotation(UUID, UUID)
    FROM PUBLIC;

-- A SET NULL foreign-key action leaves the current cache and replay head in
-- sync, but the latest transition's predecessor still proves which parent was
-- removed. Surface that fact instead of presenting the lineage loss as an
-- ordinary clean projection.
CREATE OR REPLACE FUNCTION public.company_principal_token_projection_drift(
    p_company_id UUID, p_token_id UUID
) RETURNS TABLE(
    company_id UUID, token_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    replay_row RECORD;
    lineage_parent_missing BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT replay.* INTO replay_row
      FROM public.company_replay_principal_token(p_company_id, p_token_id) AS replay;
    SELECT public.company_authority_snapshot_from_row('principal_token', to_jsonb(token))
      INTO projected_snapshot
      FROM public.company_principal_tokens AS token
     WHERE token.company_id = p_company_id AND token.id = p_token_id;
    company_id := p_company_id;
    token_id := p_token_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    IF NOT replay_row.deleted
       AND projected_snapshot IS NOT NULL
       AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot
       AND replay_row.snapshot ->> 'rotated_from' IS NULL
       AND EXISTS (
           SELECT 1
             FROM public.company_authority_events AS lineage_event
            WHERE lineage_event.company_id = p_company_id
              AND lineage_event.aggregate_kind = 'principal_token'
              AND lineage_event.aggregate_id = p_token_id
              AND lineage_event.from_snapshot ->> 'rotated_from' IS NOT NULL
              AND NOT EXISTS (
                  SELECT 1
                    FROM public.company_principal_tokens AS parent
                   WHERE parent.company_id = p_company_id
                     AND parent.id::TEXT = lineage_event.from_snapshot ->> 'rotated_from'
              )
       ) THEN
        lineage_parent_missing := TRUE;
    END IF;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN lineage_parent_missing THEN 'in_sync_lineage_parent_deleted'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_token_projection_drift(UUID, UUID)
    FROM PUBLIC;

COMMENT ON FUNCTION public.company_principal_token_before_update() IS
    'Authority projection trigger: active lifecycle transitions append history; terminal rows are immutable except FK lineage nulling after parent deletion.';
