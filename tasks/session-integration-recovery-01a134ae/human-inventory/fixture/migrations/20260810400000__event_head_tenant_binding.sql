-- Bind generic event-head exports to the caller's signed tenant context.
--
-- The exporter is SECURITY INVOKER so its event-table reads remain role-bound,
-- but that alone does not stop a runtime/read-only caller from supplying a
-- different company_id.  Keep the previous closed-world dispatcher intact
-- behind a compatibility name and make the public boundary tenant-aware.

ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_unbound_v17;

-- Keep the compatibility implementation private and put the tenant assertion
-- on the only role-callable compatibility name.  It is SECURITY DEFINER so
-- the invoker wrapper does not need direct SELECT/EXECUTE privileges on every
-- historical event table; the signed session tenant is still checked before
-- the unbound dispatcher runs.
CREATE OR REPLACE FUNCTION public.company_export_event_stream_head_tenant_legacy_v17(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN public.company_export_event_stream_head_unbound_v17(
        p_company_id,
        p_aggregate_kind,
        p_aggregate_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN public.company_export_event_stream_head_tenant_legacy_v17(
        p_company_id,
        p_aggregate_kind,
        p_aggregate_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
-- The compatibility name is deliberately private.  Renaming a PostgreSQL
-- function preserves its ACL, so leaving the old grants in place would make
-- the tenant assertion bypassable by calling the legacy name directly.
REVOKE ALL ON FUNCTION
    public.company_export_event_stream_head_unbound_v17(UUID, TEXT, UUID)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION
    public.company_export_event_stream_head_tenant_legacy_v17(UUID, TEXT, UUID)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_assert_tenant(UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head(UUID, TEXT, UUID),
            public.company_authority_assert_tenant(UUID)
            TO hsm_company_readonly;
        REVOKE EXECUTE ON FUNCTION
            public.company_export_event_stream_head_unbound_v17(UUID, TEXT, UUID)
            FROM hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head_tenant_legacy_v17(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head(UUID, TEXT, UUID),
            public.company_authority_assert_tenant(UUID)
            TO hsm_company_runtime;
        REVOKE EXECUTE ON FUNCTION
            public.company_export_event_stream_head_unbound_v17(UUID, TEXT, UUID)
            FROM hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head_tenant_legacy_v17(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) IS
    'Tenant-bound generic immutable event-stream head export; runtime/read-only callers must present the signed transaction-local company context.';
