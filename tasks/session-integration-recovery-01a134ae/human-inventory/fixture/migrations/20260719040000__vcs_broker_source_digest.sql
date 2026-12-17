ALTER TABLE company_vcs_repositories
    ADD COLUMN IF NOT EXISTS source_content_digest TEXT;

ALTER TABLE company_vcs_repositories
    DROP CONSTRAINT IF EXISTS company_vcs_repositories_source_digest_chk;
ALTER TABLE company_vcs_repositories
    ADD CONSTRAINT company_vcs_repositories_source_digest_chk CHECK (
        source_content_digest IS NULL
        OR source_content_digest ~ '^[0-9a-f]{64}$'
    );

CREATE OR REPLACE FUNCTION company_vcs_repository_admin_register(
    p_company_id UUID, p_repository_id UUID, p_canonical_root TEXT,
    p_backend TEXT, p_root_device BIGINT, p_root_inode BIGINT,
    p_generation BIGINT, p_source_content_digest TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_source_content_digest !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'VCS repository source digest is invalid';
    END IF;
    INSERT INTO public.company_vcs_repositories
       (company_id, repository_id, canonical_root, backend,
        root_device, root_inode, generation, source_content_digest, status)
    VALUES (p_company_id, p_repository_id, p_canonical_root, p_backend,
            p_root_device, p_root_inode, p_generation,
            p_source_content_digest, 'active');
END;
$$;

ALTER FUNCTION company_vcs_repository_admin_register(
    UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_repository_admin_register(
    UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_repository_admin_register(
    UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT,TEXT
) TO hsm_admin;

DROP FUNCTION IF EXISTS company_vcs_broker_resolve_repository(
    TEXT, UUID, UUID, BIGINT, UUID, UUID, TEXT, BIGINT, TEXT, TEXT
);
CREATE FUNCTION company_vcs_broker_resolve_repository(
    p_capability_hash TEXT, p_company_id UUID, p_repository_id UUID,
    p_repository_generation BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_generation BIGINT, p_backend TEXT,
    p_workspace_slug TEXT
) RETURNS TABLE(
    canonical_root TEXT,
    backend TEXT,
    root_device BIGINT,
    root_inode BIGINT,
    generation BIGINT,
    source_content_digest TEXT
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
    SELECT r.canonical_root, r.backend, r.root_device, r.root_inode,
           r.generation, r.source_content_digest
      FROM public.company_vcs_repositories r
     WHERE r.company_id=p_company_id
       AND r.repository_id=p_repository_id
       AND r.generation=p_repository_generation
       AND r.backend=p_backend
       AND r.status='active'
       AND r.source_content_digest IS NOT NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'digest-bound active Company OS VCS repository registration is unavailable';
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
