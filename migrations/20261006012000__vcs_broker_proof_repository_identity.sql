-- Bind the installed-broker probe's root-owned repository path to the
-- immutable repository identity recorded by the completed publication.
DROP FUNCTION public.company_vcs_broker_admin_completed_proof(UUID);

CREATE FUNCTION public.company_vcs_broker_admin_completed_proof(
    p_request_id UUID
) RETURNS TABLE (
    state TEXT,
    backend TEXT,
    content_digest TEXT,
    vcs_commit_id TEXT,
    vcs_change_id TEXT,
    workspace_slug TEXT,
    company_id UUID,
    repository_id UUID,
    repository_generation BIGINT,
    successor_device BIGINT,
    successor_inode BIGINT
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT p.state, p.backend, p.content_digest, p.vcs_commit_id,
           p.vcs_change_id, p.workspace_slug, p.company_id, p.repository_id,
           p.repository_generation, p.successor_device, p.successor_inode
      FROM public.company_vcs_broker_publications p
     WHERE p.request_id = p_request_id
       AND p.state = 'completed'
$$;

ALTER FUNCTION public.company_vcs_broker_admin_completed_proof(UUID)
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION public.company_vcs_broker_admin_completed_proof(UUID)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_vcs_broker_admin_completed_proof(UUID)
    TO hsm_admin;
