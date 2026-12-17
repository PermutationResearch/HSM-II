-- Forward-only extraction from the immutable workspace-intents migration.
-- The resolver was added after 20260716000000 had already shipped; keeping it
-- here preserves SQLx checksum integrity for existing Company OS databases.

CREATE OR REPLACE FUNCTION company_vcs_broker_resolve_repository(
    p_capability_hash TEXT, p_company_id UUID, p_repository_id UUID,
    p_repository_generation BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_generation BIGINT, p_backend TEXT,
    p_workspace_slug TEXT
) RETURNS TABLE(
    canonical_root TEXT,
    backend TEXT,
    root_device BIGINT,
    root_inode BIGINT,
    generation BIGINT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id,
        p_agent_id, p_generation, p_backend, p_workspace_slug
    );
    RETURN QUERY
    SELECT r.canonical_root, r.backend, r.root_device, r.root_inode, r.generation
      FROM public.company_vcs_repositories r
     WHERE r.company_id=p_company_id
       AND r.repository_id=p_repository_id
       AND r.generation=p_repository_generation
       AND r.backend=p_backend
       AND r.status='active';
    IF NOT FOUND THEN
        RAISE EXCEPTION 'active Company OS VCS repository registration is unavailable';
    END IF;
END;
$$;

ALTER FUNCTION company_vcs_broker_resolve_repository(
    TEXT, UUID, UUID, BIGINT, UUID, UUID, TEXT, BIGINT, TEXT, TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_resolve_repository(
    TEXT, UUID, UUID, BIGINT, UUID, UUID, TEXT, BIGINT, TEXT, TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_resolve_repository(
    TEXT, UUID, UUID, BIGINT, UUID, UUID, TEXT, BIGINT, TEXT, TEXT
) TO hsm_vcs_broker;
