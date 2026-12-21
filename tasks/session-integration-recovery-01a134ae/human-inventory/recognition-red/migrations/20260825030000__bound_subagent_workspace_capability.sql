-- Ordinary governed subagents receive a broker-managed copy-on-write workspace
-- after the canonical worker admission transaction has bound their exact run.
-- This narrow issuer is the only bridge from that immutable spawn identity to
-- a VCS workspace capability. It cannot mint authority for an arbitrary path.

CREATE OR REPLACE FUNCTION public.company_vcs_workspace_issue_bound_subagent_capability(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_spawn_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID,
    p_agent_id TEXT,
    p_repository_id UUID,
    p_repository_generation BIGINT,
    p_task_id UUID,
    p_generation BIGINT,
    p_backend TEXT,
    p_parent_workspace_slug TEXT,
    p_workspace_slug TEXT,
    p_expires_at TIMESTAMPTZ
) RETURNS TEXT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_parent_run_id UUID;
    v_parent_task_id UUID;
    v_child_task_id UUID;
    v_child_run_id UUID;
    v_dispatch_generation UUID;
    v_spawn_state TEXT;
    v_child_status TEXT;
    v_child_external_system TEXT;
    v_source_repository_id UUID;
    v_source_repository_generation BIGINT;
    v_source_generation BIGINT;
    v_source_backend TEXT;
    v_source_workspace_slug TEXT;
    v_parent_is_subagent BOOLEAN;
    v_expected_workspace_slug TEXT;
    v_existing_capability TEXT;
BEGIN
    IF p_capability_hash IS NULL OR p_capability_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'bound subagent capability hash has invalid shape';
    END IF;
    IF p_company_id IS NULL OR p_spawn_id IS NULL OR p_run_id IS NULL
       OR p_dispatch_generation IS NULL OR p_repository_id IS NULL
       OR p_task_id IS NULL THEN
        RAISE EXCEPTION 'bound subagent capability identity is incomplete';
    END IF;
    IF btrim(COALESCE(p_agent_id, '')) = '' OR length(p_agent_id) > 128
       OR p_repository_generation <= 0 OR p_generation < 0
       OR p_backend NOT IN ('git', 'jujutsu')
       OR btrim(COALESCE(p_parent_workspace_slug, '')) = ''
       OR btrim(COALESCE(p_workspace_slug, '')) = ''
       OR p_expires_at <= clock_timestamp() THEN
        RAISE EXCEPTION 'bound subagent capability scope is invalid';
    END IF;

    SELECT spawn.parent_run_id,
           spawn.parent_task_id,
           spawn.child_task_id,
           spawn.child_run_id,
           spawn.dispatch_generation,
           spawn.state,
           child.status,
           child.external_system
      INTO v_parent_run_id,
           v_parent_task_id,
           v_child_task_id,
           v_child_run_id,
           v_dispatch_generation,
           v_spawn_state,
           v_child_status,
           v_child_external_system
      FROM public.company_os_subagent_spawns spawn
      JOIN public.agent_runs_stored child
        ON child.company_id = spawn.company_id
       AND child.id = spawn.child_run_id
     WHERE spawn.company_id = p_company_id
       AND spawn.id = p_spawn_id;
    IF NOT FOUND
       OR v_spawn_state <> 'bound'
       OR v_child_status <> 'running'
       OR v_child_external_system <> 'hsm'
       OR v_child_task_id IS DISTINCT FROM p_task_id
       OR v_child_run_id IS DISTINCT FROM p_run_id
       OR v_dispatch_generation IS DISTINCT FROM p_dispatch_generation THEN
        RAISE EXCEPTION 'bound subagent capability requires the exact canonical run binding';
    END IF;

    v_expected_workspace_slug := 'workspace-' || replace(p_spawn_id::TEXT, '-', '');
    IF p_workspace_slug IS DISTINCT FROM v_expected_workspace_slug THEN
        RAISE EXCEPTION 'bound subagent workspace slug is not derived from the spawn identity';
    END IF;

    -- Nested delegation must fork from the live parent subagent clone. A
    -- top-level child forks from the parent run's immutable publication.
    SELECT clone.repository_id,
           clone.repository_generation,
           clone.generation,
           clone.backend,
           clone.clone_workspace_slug
      INTO v_source_repository_id,
           v_source_repository_generation,
           v_source_generation,
           v_source_backend,
           v_source_workspace_slug
      FROM public.company_vcs_broker_workspace_clones clone
      JOIN public.company_os_subagent_spawns parent_spawn
        ON parent_spawn.company_id = clone.company_id
       AND parent_spawn.child_task_id = clone.task_id
       AND parent_spawn.child_run_id = clone.run_id
       AND clone.clone_workspace_slug =
           'workspace-' || replace(parent_spawn.id::TEXT, '-', '')
     WHERE clone.company_id = p_company_id
       AND clone.task_id = v_parent_task_id
       AND clone.run_id = v_parent_run_id
       AND clone.state = 'created'
     ORDER BY clone.created_at DESC, clone.clone_workspace_slug DESC
     LIMIT 1;

    IF NOT FOUND THEN
        SELECT EXISTS(
            SELECT 1 FROM public.company_os_subagent_spawns parent_spawn
             WHERE parent_spawn.company_id = p_company_id
               AND parent_spawn.child_run_id = v_parent_run_id
        ) INTO v_parent_is_subagent;
        IF v_parent_is_subagent THEN
            RAISE EXCEPTION 'nested subagent capability requires the live governed parent clone';
        END IF;
        SELECT publication.repository_id,
               publication.repository_generation,
               publication.workspace_generation,
               publication.backend,
               publication.workspace_slug
          INTO v_source_repository_id,
               v_source_repository_generation,
               v_source_generation,
               v_source_backend,
               v_source_workspace_slug
          FROM public.company_vcs_broker_publications publication
         WHERE publication.company_id = p_company_id
           AND publication.task_id = v_parent_task_id
           AND publication.run_id = v_parent_run_id
           AND publication.state = 'completed'
         ORDER BY publication.completed_at DESC, publication.request_id DESC
         LIMIT 1;
    END IF;
    IF v_source_workspace_slug IS NULL THEN
        RAISE EXCEPTION 'bound subagent capability requires a managed parent workspace';
    END IF;
    IF p_repository_id IS DISTINCT FROM v_source_repository_id
       OR p_repository_generation IS DISTINCT FROM v_source_repository_generation
       OR p_generation IS DISTINCT FROM v_source_generation
       OR p_backend IS DISTINCT FROM v_source_backend
       OR p_parent_workspace_slug IS DISTINCT FROM v_source_workspace_slug THEN
        RAISE EXCEPTION 'bound subagent capability does not match parent workspace identity';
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

ALTER FUNCTION public.company_vcs_workspace_issue_bound_subagent_capability(
    TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TEXT,TIMESTAMPTZ
) OWNER TO hsm_vcs_ledger_owner;
GRANT SELECT ON public.company_os_subagent_spawns,
    public.agent_runs_stored,
    public.company_vcs_broker_publications,
    public.company_vcs_broker_workspace_clones
    TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION public.company_vcs_workspace_issue_bound_subagent_capability(
    TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TEXT,TIMESTAMPTZ
) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_vcs_workspace_issue_bound_subagent_capability(
            TEXT,UUID,UUID,UUID,UUID,TEXT,UUID,BIGINT,UUID,BIGINT,TEXT,TEXT,TEXT,TIMESTAMPTZ
        ) TO hsm_company_runtime;
    END IF;
END
$$;
