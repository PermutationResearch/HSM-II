-- Proactive expiry warning for scoped delegations.
--
-- Expiry used to be observed only when a later delegation request happened to
-- call company_delegation_expire_sweep().  That turns an approaching outage
-- into a silent one.  This projection is append-only and idempotent: one row
-- (and one system receipt) is emitted for each delegation/expiry/threshold
-- tuple, while the authority projection remains the source of truth.

CREATE TABLE IF NOT EXISTS public.company_delegation_expiry_alerts (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    delegation_id    UUID NOT NULL,
    grantor          TEXT NOT NULL,
    grantee          TEXT NOT NULL,
    grantor_kind     TEXT NOT NULL,
    grantor_id       UUID NOT NULL,
    grantee_kind     TEXT NOT NULL,
    grantee_id       UUID NOT NULL,
    action_scope     TEXT NOT NULL,
    expires_at       TIMESTAMPTZ NOT NULL,
    threshold_seconds BIGINT NOT NULL,
    remaining_seconds BIGINT NOT NULL,
    as_of            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    created_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_delegation_expiry_alert_threshold_chk
        CHECK (threshold_seconds BETWEEN 1 AND 2592000),
    CONSTRAINT company_delegation_expiry_alert_remaining_chk
        CHECK (remaining_seconds >= 0 AND remaining_seconds <= threshold_seconds),
    CONSTRAINT company_delegation_expiry_alert_identity_kind_chk
        CHECK (grantor_kind IN ('company_agent', 'agent_binding')
               AND grantee_kind IN ('company_agent', 'agent_binding')),
    CONSTRAINT company_delegation_expiry_alert_identity_chk
        CHECK (btrim(grantor) <> '' AND btrim(grantee) <> '' AND btrim(action_scope) <> '')
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_delegation_expiry_alert_identity
    ON public.company_delegation_expiry_alerts
       (company_id, delegation_id, expires_at, threshold_seconds);
CREATE INDEX IF NOT EXISTS idx_company_delegation_expiry_alerts_company_created
    ON public.company_delegation_expiry_alerts(company_id, created_at DESC);

CREATE OR REPLACE FUNCTION public.company_delegation_expiry_alerts_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion is the deliberate tenant erasure boundary.  The
    -- cascade may remove alert rows after the company row is gone; all other
    -- UPDATE/DELETE attempts are evidence tampering.
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION USING ERRCODE = '55000',
        MESSAGE = 'company_delegation_expiry_alerts is append-only';
END;
$$;

-- The default warning window is deliberately represented as data.  A tenant
-- may later add one to four windows without changing the worker or migration;
-- an absent row means the conservative 24-hour default.
CREATE TABLE IF NOT EXISTS public.company_delegation_expiry_warning_windows (
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    threshold_seconds BIGINT NOT NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, threshold_seconds),
    CONSTRAINT company_delegation_expiry_warning_window_chk
        CHECK (threshold_seconds BETWEEN 1 AND 2592000)
);

-- Warning windows are authority configuration, not an ungoverned runtime
-- knob.  The admin-only definer routine keeps the mutation in the same
-- owner/admin + tenant boundary as policy changes while the worker remains
-- read-only against this table.
CREATE OR REPLACE FUNCTION public.company_delegation_expiry_warning_window_set(
    p_company_id UUID,
    p_actor_id UUID,
    p_threshold_seconds BIGINT,
    p_enabled BOOLEAN
) RETURNS VOID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- The warning-window mutation is a tenant authority operation even when
    -- reached through the SECURITY DEFINER function.  Re-assert the
    -- transaction-local tenant binding and serialize it with delegation
    -- grants/revocations and the supervised sweep before reading or changing
    -- configuration.
    PERFORM public.company_authority_assert_tenant(p_company_id);
    PERFORM pg_advisory_xact_lock(
        hashtextextended(p_company_id::text, 7046029254386353131)
    );
    IF p_threshold_seconds IS NULL OR p_threshold_seconds < 1
       OR p_threshold_seconds > 2592000 THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'delegation expiry warning window must be between 1 and 2592000 seconds';
    END IF;
    IF p_enabled IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'delegation expiry warning window enabled flag is required';
    END IF;
    -- Keep the conservative default present whenever configuration is changed.
    -- Materializing it before the cardinality check means a tenant cannot add
    -- four custom windows before its first sweep and thereby create five rows.
    INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
    VALUES (p_company_id, 86400)
    ON CONFLICT DO NOTHING;
    IF NOT p_enabled AND p_threshold_seconds = 86400 THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'the conservative 24-hour delegation expiry warning window cannot be disabled';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agents
         WHERE company_id = p_company_id AND id = p_actor_id
           AND status = 'active' AND lower(role) IN ('owner', 'admin')
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'active owner/admin principal required for expiry warning configuration';
    END IF;
    IF p_enabled THEN
        IF (SELECT count(*) FROM public.company_delegation_expiry_warning_windows
             WHERE company_id = p_company_id
               AND threshold_seconds <> p_threshold_seconds) >= 4 THEN
            RAISE EXCEPTION USING ERRCODE = '54000',
                MESSAGE = 'at most four delegation expiry warning windows may be configured';
        END IF;
        INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
        VALUES (p_company_id, p_threshold_seconds)
        ON CONFLICT DO NOTHING;
    ELSE
        DELETE FROM public.company_delegation_expiry_warning_windows
         WHERE company_id = p_company_id AND threshold_seconds = p_threshold_seconds;
    END IF;
END;
$$;

COMMENT ON FUNCTION public.company_delegation_expiry_warning_window_set(UUID, UUID, BIGINT, BOOLEAN)
IS 'Governed owner/admin configuration for tenant-scoped delegation expiry warning windows.';

REVOKE ALL ON FUNCTION public.company_delegation_expiry_warning_window_set(UUID, UUID, BIGINT, BOOLEAN) FROM PUBLIC;

ALTER TABLE public.company_delegation_expiry_warning_windows ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_delegation_expiry_warning_windows;
CREATE POLICY company_isolation ON public.company_delegation_expiry_warning_windows
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE ALL ON public.company_delegation_expiry_warning_windows FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_delegation_expiry_warning_windows TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_delegation_expiry_warning_windows TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_delegation_expiry_warning_windows TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_delegation_expiry_warning_window_set(UUID, UUID, BIGINT, BOOLEAN)
            TO hsm_company_runtime;
    END IF;
END
$do$;

DROP TRIGGER IF EXISTS company_delegation_expiry_alerts_append_only
    ON public.company_delegation_expiry_alerts;
CREATE TRIGGER company_delegation_expiry_alerts_append_only
BEFORE UPDATE OR DELETE ON public.company_delegation_expiry_alerts
FOR EACH ROW EXECUTE FUNCTION public.company_delegation_expiry_alerts_forbid_mutation();

ALTER TABLE public.company_delegation_expiry_alerts ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_delegation_expiry_alerts;
CREATE POLICY company_isolation ON public.company_delegation_expiry_alerts
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_delegation_expiry_alert_sweep(
    p_company_id UUID
) RETURNS BIGINT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    delegation RECORD;
    alert_id UUID;
    emitted BIGINT := 0;
    remaining BIGINT;
    as_of TIMESTAMPTZ := clock_timestamp();
    chain_count BIGINT;
    chain_live BOOLEAN;
    chain_has_root BOOLEAN;
    chain_identity_bound BOOLEAN;
    chain_depth_exhausted BOOLEAN;
    chain_root_authorized BOOLEAN;
    warning_window RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);

    -- Serialize with grants, revocations, and projection repair for this
    -- tenant.  The expiry sweep itself is intentionally first so an already
    -- expired row cannot produce an approaching-expiry warning.
    PERFORM pg_advisory_xact_lock(
        hashtextextended(p_company_id::text, 7046029254386353131)
    );
    PERFORM public.company_delegation_expire_sweep(p_company_id);
    as_of := clock_timestamp();

    -- Materialize the documented default before scanning.  The first tick for
    -- a tenant must be able to emit an alert; inserting the row after the
    -- loops would defer that evidence by one whole worker interval.
    INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
    VALUES (p_company_id, 86400)
    ON CONFLICT DO NOTHING;

    FOR warning_window IN
        SELECT window_row.threshold_seconds
          FROM public.company_delegation_expiry_warning_windows window_row
         WHERE window_row.company_id = p_company_id
         ORDER BY window_row.threshold_seconds
    LOOP
        FOR delegation IN
            SELECT d.id, d.grantor, d.grantee, d.grantor_kind, d.grantor_id,
                   d.grantee_kind, d.grantee_id, d.action_scope, d.expires_at
              FROM public.company_delegations d
             WHERE d.company_id = p_company_id
               AND d.status = 'active'
               AND d.expires_at > as_of
               AND d.expires_at <= as_of + warning_window.threshold_seconds * interval '1 second'
             ORDER BY d.expires_at, d.id
        LOOP
            -- Re-derive effective authority from the complete parent chain.
            -- A child row is not alertable when a parent is revoked/expired,
            -- identities are no longer active, the root grantor is not an
            -- owner/admin, or a corrupted cycle/depth truncation is present.
            WITH RECURSIVE chain AS (
                SELECT d.id, d.parent_delegation_id, d.status, d.expires_at,
                       d.grantor_kind, d.grantor_id, d.grantee_kind, d.grantee_id,
                       d.depth, ARRAY[d.id]::UUID[] AS path, 0 AS hops
                  FROM public.company_delegations d
                 WHERE d.company_id = p_company_id AND d.id = delegation.id
                UNION ALL
                SELECT parent.id, parent.parent_delegation_id, parent.status,
                       parent.expires_at, parent.grantor_kind, parent.grantor_id,
                       parent.grantee_kind, parent.grantee_id, parent.depth,
                       child.path || parent.id, child.hops + 1
                  FROM chain child
                  JOIN public.company_delegations parent
                    ON parent.company_id = p_company_id
                   AND parent.id = child.parent_delegation_id
                 WHERE child.hops < 4
                   AND NOT parent.id = ANY(child.path)
            )
            SELECT count(*),
                   bool_and(status = 'active' AND expires_at > as_of),
                   bool_or(parent_delegation_id IS NULL),
                   bool_and(
                       (grantor_kind = 'company_agent' AND EXISTS (
                           SELECT 1 FROM public.company_agents a
                            WHERE a.company_id = p_company_id AND a.id = chain.grantor_id
                              AND a.status = 'active'
                       )) OR
                       (grantor_kind = 'agent_binding' AND EXISTS (
                           SELECT 1 FROM public.agent_bindings b
                            WHERE b.company_id = p_company_id AND b.id = chain.grantor_id
                              AND b.status = 'active'
                       ))
                   ) AND bool_and(
                       (grantee_kind = 'company_agent' AND EXISTS (
                           SELECT 1 FROM public.company_agents a
                            WHERE a.company_id = p_company_id AND a.id = chain.grantee_id
                              AND a.status = 'active'
                       )) OR
                       (grantee_kind = 'agent_binding' AND EXISTS (
                           SELECT 1 FROM public.agent_bindings b
                            WHERE b.company_id = p_company_id AND b.id = chain.grantee_id
                              AND b.status = 'active'
                       ))
                   ),
                   bool_or(hops = 4 AND parent_delegation_id IS NOT NULL),
                   bool_or(
                       parent_delegation_id IS NULL
                       AND grantor_kind = 'company_agent'
                       AND EXISTS (
                           SELECT 1
                             FROM public.company_agents root_agent
                            WHERE root_agent.company_id = p_company_id
                              AND root_agent.id = chain.grantor_id
                              AND root_agent.status = 'active'
                              AND lower(root_agent.role) IN ('owner', 'admin')
                       )
                   )
              INTO chain_count, chain_live, chain_has_root, chain_identity_bound,
                   chain_depth_exhausted, chain_root_authorized
              FROM chain;

            IF chain_count = 0 OR NOT chain_live OR NOT chain_has_root
               OR NOT chain_identity_bound OR chain_depth_exhausted
               OR NOT chain_root_authorized THEN
                CONTINUE;
            END IF;

            remaining := GREATEST(
                0,
                floor(EXTRACT(EPOCH FROM (delegation.expires_at - as_of)))::BIGINT
            );
            INSERT INTO public.company_delegation_expiry_alerts(
                company_id, delegation_id, grantor, grantee, grantor_kind,
                grantor_id, grantee_kind, grantee_id, action_scope, expires_at,
                threshold_seconds, remaining_seconds, as_of
            ) VALUES (
                p_company_id, delegation.id, delegation.grantor, delegation.grantee,
                delegation.grantor_kind, delegation.grantor_id, delegation.grantee_kind,
                delegation.grantee_id, delegation.action_scope, delegation.expires_at,
                warning_window.threshold_seconds, remaining, as_of
            )
            ON CONFLICT (company_id, delegation_id, expires_at, threshold_seconds)
            DO NOTHING
            RETURNING id INTO alert_id;

            IF alert_id IS NOT NULL THEN
                -- `governance_events` is a retention-filtered view in the
                -- canonical schema and is intentionally not insertable.  The
                -- stored ledger is the append-only write authority; the view
                -- remains the read surface for operators.
                INSERT INTO public.governance_events_stored(
                    company_id, actor, action, subject_type, subject_id,
                    payload, severity, origin
                ) VALUES (
                    p_company_id,
                    'automation:delegation-expiry-alerts',
                    'company_delegation_expiry_alert',
                    'company_delegation_expiry_alert',
                    alert_id::text,
                    jsonb_build_object(
                        'schema', 'hsm.company_os.delegation_expiry_alert.v1',
                        'alert_id', alert_id,
                        'delegation_id', delegation.id,
                        'grantor', delegation.grantor,
                        'grantee', delegation.grantee,
                        'grantor_kind', delegation.grantor_kind,
                        'grantor_id', delegation.grantor_id,
                        'grantee_kind', delegation.grantee_kind,
                        'grantee_id', delegation.grantee_id,
                        'action_scope', delegation.action_scope,
                        'expires_at', delegation.expires_at,
                        'threshold_seconds', warning_window.threshold_seconds,
                        'remaining_seconds', remaining,
                        'as_of', as_of
                    ),
                    'warn',
                    'system'
                );
                emitted := emitted + 1;
            END IF;
            alert_id := NULL;
        END LOOP;
    END LOOP;
    RETURN emitted;
END;
$$;

COMMENT ON FUNCTION public.company_delegation_expiry_alert_sweep(UUID) IS
    'Idempotently records approaching delegation expiries and system governance receipts under tenant authority.';

REVOKE ALL ON public.company_delegation_expiry_alerts FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_expiry_alerts_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_expiry_alert_sweep(UUID) FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_delegation_expiry_alerts TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_delegation_expiry_alert_sweep(UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_delegation_expiry_alerts TO hsm_company_reconciler;
        GRANT EXECUTE ON FUNCTION public.company_delegation_expiry_alert_sweep(UUID)
            TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_delegation_expiry_alerts TO hsm_company_readonly;
    END IF;
END
$do$;
