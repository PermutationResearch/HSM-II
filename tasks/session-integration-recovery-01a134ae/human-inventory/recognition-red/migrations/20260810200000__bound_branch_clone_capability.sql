-- The runtime lane may prepare a branch only after the canonical worker has
-- bound the exact child run.  It must not SET ROLE hsm_admin: production
-- company_runtime_login is deliberately not a member of that bypass role.
-- This narrow SECURITY DEFINER bridge lets the runtime request the clone
-- capability only for that already-bound, still-executing branch identity.

CREATE OR REPLACE FUNCTION public.company_vcs_workspace_issue_bound_branch_capability(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_branch_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID,
    p_agent_id TEXT,
    p_repository_id UUID,
    p_repository_generation BIGINT,
    p_task_id UUID,
    p_generation BIGINT,
    p_backend TEXT,
    p_workspace_slug TEXT,
    p_expires_at TIMESTAMPTZ
) RETURNS TEXT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_branch_task_id UUID;
    v_parent_run_id UUID;
    v_parent_task_id UUID;
    v_branch_workspace_slug TEXT;
    v_branch_state TEXT;
    v_winner_branch_id UUID;
    v_parent_repository_id UUID;
    v_parent_repository_generation BIGINT;
    v_parent_workspace_generation BIGINT;
    v_parent_backend TEXT;
    v_existing_capability TEXT;
BEGIN
    IF p_capability_hash IS NULL OR p_capability_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'bound branch capability hash has invalid shape';
    END IF;
    IF p_company_id IS NULL OR p_branch_id IS NULL OR p_run_id IS NULL
       OR p_dispatch_generation IS NULL OR p_repository_id IS NULL
       OR p_task_id IS NULL THEN
        RAISE EXCEPTION 'bound branch capability identity is incomplete';
    END IF;
    IF btrim(COALESCE(p_agent_id, '')) = '' OR length(p_agent_id) > 128
       OR p_repository_generation <= 0 OR p_generation < 0
       OR p_backend NOT IN ('git', 'jujutsu')
       OR btrim(COALESCE(p_workspace_slug, '')) = ''
       OR p_expires_at <= clock_timestamp() THEN
        RAISE EXCEPTION 'bound branch capability scope is invalid';
    END IF;

    SELECT intent.branch_task_id,
           intent.parent_run_id,
           intent.parent_task_id,
           branch.workspace_slug,
           branch.state,
           fork.winner_branch_id
      INTO v_branch_task_id,
           v_parent_run_id,
           v_parent_task_id,
           v_branch_workspace_slug,
           v_branch_state,
           v_winner_branch_id
      FROM public.company_os_run_fork_branch_execution_intents intent
      JOIN public.company_os_run_fork_branches branch
        ON branch.company_id = intent.company_id
       AND branch.fork_id = intent.fork_id
       AND branch.id = intent.branch_id
      JOIN public.company_os_run_forks fork
        ON fork.company_id = intent.company_id
       AND fork.id = intent.fork_id
     WHERE intent.company_id = p_company_id
       AND intent.branch_id = p_branch_id
       AND intent.state = 'bound'
       AND intent.branch_run_id = p_run_id
       AND intent.dispatch_generation = p_dispatch_generation;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'bound branch capability requires the exact canonical run binding';
    END IF;
    IF v_branch_state <> 'executing' OR v_winner_branch_id IS NOT NULL THEN
        RAISE EXCEPTION 'bound branch capability is refused after Gate settlement';
    END IF;
    IF p_task_id IS DISTINCT FROM v_branch_task_id
       OR p_workspace_slug IS DISTINCT FROM v_branch_workspace_slug THEN
        RAISE EXCEPTION 'bound branch capability task or workspace identity does not match';
    END IF;

    SELECT publication.repository_id,
           publication.repository_generation,
           publication.workspace_generation,
           publication.backend
      INTO v_parent_repository_id,
           v_parent_repository_generation,
           v_parent_workspace_generation,
           v_parent_backend
      FROM public.company_vcs_broker_publications publication
     WHERE publication.company_id = p_company_id
       AND publication.task_id = v_parent_task_id
       AND publication.run_id = v_parent_run_id
       AND publication.state = 'completed'
     ORDER BY publication.completed_at DESC, publication.request_id DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'bound branch capability requires a completed parent publication';
    END IF;
    IF p_repository_id IS DISTINCT FROM v_parent_repository_id
       OR p_repository_generation IS DISTINCT FROM v_parent_repository_generation
       OR p_generation IS DISTINCT FROM v_parent_workspace_generation
       OR p_backend IS DISTINCT FROM v_parent_backend THEN
        RAISE EXCEPTION 'bound branch capability does not match parent publication identity';
    END IF;

    SELECT capability_hash
      INTO v_existing_capability
      FROM public.company_vcs_workspace_capabilities capability
     WHERE capability.company_id = p_company_id
       AND capability.repository_id = p_repository_id
       AND capability.repository_generation = p_repository_generation
       AND capability.task_id = p_task_id
       AND capability.run_id = p_run_id
       AND capability.agent_id = p_agent_id
       AND capability.generation = p_generation
       AND capability.backend = p_backend
       AND capability.workspace_slug = p_workspace_slug
       AND capability.status = 'active'
       AND capability.expires_at > clock_timestamp()
     ORDER BY capability.issued_at DESC, capability.capability_hash DESC
     LIMIT 1;
    IF v_existing_capability IS NOT NULL THEN
        RETURN v_existing_capability;
    END IF;

    PERFORM public.company_vcs_workspace_admin_issue_capability(
        p_capability_hash,
        p_company_id,
        p_repository_id,
        p_repository_generation,
        p_task_id,
        p_run_id,
        p_agent_id,
        p_generation,
        p_backend,
        p_workspace_slug,
        p_expires_at
    );
    RETURN p_capability_hash;
END;
$$;

-- The wrapper is owned by the VCS ledger role because it writes the VCS
-- capability ledger through the existing admin function.  It receives only
-- SELECT access to the branch/run/publication identities needed to fence its
-- scope; callers never receive raw table DML.
ALTER FUNCTION public.company_vcs_workspace_issue_bound_branch_capability(
    TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TIMESTAMPTZ
) OWNER TO hsm_vcs_ledger_owner;
GRANT SELECT ON public.company_os_run_fork_branch_execution_intents,
    public.company_os_run_fork_branches,
    public.company_os_run_forks,
    public.company_vcs_broker_publications
    TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION public.company_vcs_workspace_issue_bound_branch_capability(
    TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TIMESTAMPTZ
) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_vcs_workspace_issue_bound_branch_capability(
            TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TIMESTAMPTZ
        ) TO hsm_company_runtime;
    END IF;
END
$$;
