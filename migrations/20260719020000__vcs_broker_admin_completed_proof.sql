-- Root-installed acceptance probes use the same restricted database URL as
-- the broker. They must not gain table SELECT merely to verify one completed
-- request, so expose only immutable proof for an exact globally unique ID to
-- an authenticated Company OS administrator role.
CREATE OR REPLACE FUNCTION company_vcs_broker_admin_completed_proof(
    p_request_id UUID
) RETURNS TABLE (
    state TEXT,
    backend TEXT,
    content_digest TEXT,
    vcs_commit_id TEXT,
    vcs_change_id TEXT,
    workspace_slug TEXT,
    successor_device BIGINT,
    successor_inode BIGINT
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT p.state, p.backend, p.content_digest, p.vcs_commit_id,
           p.vcs_change_id, p.workspace_slug,
           p.successor_device, p.successor_inode
      FROM public.company_vcs_broker_publications p
     WHERE p.request_id = p_request_id
       AND p.state = 'completed'
$$;

ALTER FUNCTION company_vcs_broker_admin_completed_proof(UUID)
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_admin_completed_proof(UUID)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_admin_completed_proof(UUID)
    TO hsm_admin;
