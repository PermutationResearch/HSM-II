-- Expose exact run fences without broad protected-storage privileges.
CREATE OR REPLACE FUNCTION public.company_worker_environment_lock_active_run(
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    matched BOOLEAN;
BEGIN
    IF p_company_id IS NULL
       OR p_company_id IS DISTINCT FROM public.app_current_company_id() THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'worker environment run lock tenant context mismatch';
    END IF;

    SELECT TRUE
      INTO matched
      FROM public.agent_runs_stored AS run
     WHERE run.company_id = p_company_id
       AND run.id = p_run_id
       AND run.company_agent_id = p_company_agent_id
       AND run.task_id = p_task_id
       AND run.status = 'running'
       AND run.meta->>'dispatch_generation' = p_dispatch_generation::TEXT
     FOR UPDATE;
    RETURN COALESCE(matched, FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_worker_environment_run_fence_active(
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_company_id IS NULL
       OR p_company_id IS DISTINCT FROM public.app_current_company_id() THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'worker environment run fence tenant context mismatch';
    END IF;

    RETURN EXISTS (
        SELECT 1
          FROM public.agent_runs_stored AS run
         WHERE run.company_id = p_company_id
           AND run.id = p_run_id
           AND run.company_agent_id = p_company_agent_id
           AND run.task_id = p_task_id
           AND run.status = 'running'
           AND run.meta->>'dispatch_generation' = p_dispatch_generation::TEXT
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_worker_environment_run_cleanup_required(
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    cleanup_required BOOLEAN;
BEGIN
    IF p_company_id IS NULL
       OR p_company_id IS DISTINCT FROM public.app_current_company_id() THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'worker environment cleanup tenant context mismatch';
    END IF;

    SELECT run.status <> 'running'
           OR run.meta->>'dispatch_generation' IS DISTINCT FROM p_dispatch_generation::TEXT
           OR (run.worker_lease_expires_at IS NOT NULL
               AND run.worker_lease_expires_at <= clock_timestamp())
      INTO cleanup_required
      FROM public.agent_runs_stored AS run
     WHERE run.company_id = p_company_id
       AND run.id = p_run_id
       AND run.company_agent_id = p_company_agent_id
       AND run.task_id = p_task_id;

    -- The lease FK normally makes a missing run impossible. Treat an identity
    -- mismatch or corrupt orphan as cleanup-required rather than leaking it.
    RETURN COALESCE(cleanup_required, TRUE);
END
$$;

REVOKE ALL ON FUNCTION public.company_worker_environment_lock_active_run(
    UUID, UUID, UUID, UUID, UUID
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_run_fence_active(
    UUID, UUID, UUID, UUID, UUID
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_run_cleanup_required(
    UUID, UUID, UUID, UUID, UUID
) FROM PUBLIC;

GRANT EXECUTE ON FUNCTION public.company_worker_environment_lock_active_run(
    UUID, UUID, UUID, UUID, UUID
) TO hsm_company_migration_owner;
GRANT EXECUTE ON FUNCTION public.company_worker_environment_run_fence_active(
    UUID, UUID, UUID, UUID, UUID
) TO hsm_company_runtime, hsm_company_migration_owner;
GRANT EXECUTE ON FUNCTION public.company_worker_environment_run_cleanup_required(
    UUID, UUID, UUID, UUID, UUID
) TO hsm_company_runtime, hsm_company_migration_owner;

-- Match the authoritative run storage owner in SQLx fixtures and deployments.
-- Grants are established before ownership transfer, as in 20260803120000.
DO $owner$
DECLARE
    run_owner NAME;
BEGIN
    SELECT role.rolname
      INTO STRICT run_owner
      FROM pg_catalog.pg_class AS relation
      JOIN pg_catalog.pg_roles AS role ON role.oid = relation.relowner
     WHERE relation.oid = 'public.agent_runs_stored'::regclass;

    -- Every helper performs the signed tenant-context check. Refuse the
    -- migration if the canonical run owner cannot execute that guard rather
    -- than installing helpers that fail only at runtime.
    IF NOT has_function_privilege(
        run_owner,
        'public.app_current_company_id()',
        'EXECUTE'
    ) THEN
        RAISE EXCEPTION
            'agent_runs_stored owner % cannot execute app_current_company_id()',
            run_owner;
    END IF;

    EXECUTE format(
        'ALTER FUNCTION public.company_worker_environment_lock_active_run(UUID,UUID,UUID,UUID,UUID) OWNER TO %I',
        run_owner
    );
    EXECUTE format(
        'ALTER FUNCTION public.company_worker_environment_run_fence_active(UUID,UUID,UUID,UUID,UUID) OWNER TO %I',
        run_owner
    );
    EXECUTE format(
        'ALTER FUNCTION public.company_worker_environment_run_cleanup_required(UUID,UUID,UUID,UUID,UUID) OWNER TO %I',
        run_owner
    );
END
$owner$;

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_transition(
    p_action TEXT,
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID,
    p_lease_id UUID DEFAULT NULL,
    p_resource_kind TEXT DEFAULT NULL,
    p_provider TEXT DEFAULT NULL,
    p_ref_envelope TEXT DEFAULT NULL,
    p_ref_digest TEXT DEFAULT NULL,
    p_tool_allowlist_digest TEXT DEFAULT NULL,
    p_policy_revision TEXT DEFAULT NULL,
    p_terminal_reason TEXT DEFAULT NULL
) RETURNS UUID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_lease public.company_worker_environment_leases%ROWTYPE;
    v_lease_id UUID;
    v_existing_provider TEXT;
    v_existing_digest TEXT;
BEGIN
    IF p_company_id IS NULL OR p_company_id IS DISTINCT FROM public.app_current_company_id()
       OR p_company_agent_id IS NULL OR p_task_id IS NULL OR p_run_id IS NULL
       OR p_dispatch_generation IS NULL THEN
        RAISE EXCEPTION 'worker environment lease identity or tenant context is invalid' USING ERRCODE = '42501';
    END IF;

    IF p_action = 'acquire' THEN
        IF p_lease_id IS NOT NULL OR p_tool_allowlist_digest !~ '^sha256:[0-9a-f]{64}$'
           OR btrim(COALESCE(p_policy_revision, '')) = '' THEN
            RAISE EXCEPTION 'worker environment lease acquisition contract is invalid';
        END IF;
        IF NOT public.company_worker_environment_lock_active_run(
            p_company_id,
            p_company_agent_id,
            p_task_id,
            p_run_id,
            p_dispatch_generation
        ) THEN
            RAISE EXCEPTION 'lease acquisition requires the exact active bot run'
                USING ERRCODE = '42501';
        END IF;
        INSERT INTO public.company_worker_environment_leases(
            company_id, company_agent_id, task_id, run_id, dispatch_generation,
            tool_allowlist_digest, policy_revision
        ) VALUES (
            p_company_id, p_company_agent_id, p_task_id, p_run_id, p_dispatch_generation,
            p_tool_allowlist_digest, p_policy_revision
        ) ON CONFLICT (company_id, run_id, dispatch_generation) DO NOTHING
        RETURNING lease_id INTO v_lease_id;
        IF v_lease_id IS NOT NULL THEN
            PERFORM public.company_worker_environment_lease_event_append(
                p_company_id, v_lease_id, 'acquired',
                jsonb_build_object('company_agent_id', p_company_agent_id,
                    'task_id', p_task_id, 'run_id', p_run_id,
                    'tool_allowlist_digest', p_tool_allowlist_digest,
                    'policy_revision', p_policy_revision)
            );
            RETURN v_lease_id;
        END IF;
        -- The inserting dispatcher alone may provision resources. Returning an
        -- existing provisioning lease would let a duplicate dispatch clean up
        -- the first dispatcher's workspace or browser while it is attaching.
        RAISE EXCEPTION 'worker environment lease already acquired for this run generation'
            USING ERRCODE = '23505';
    END IF;

    IF p_lease_id IS NULL THEN
        RAISE EXCEPTION 'worker environment lease id is required';
    END IF;
    SELECT * INTO v_lease
      FROM public.company_worker_environment_leases
     WHERE lease_id = p_lease_id AND company_id = p_company_id
       AND company_agent_id = p_company_agent_id AND task_id = p_task_id AND run_id = p_run_id
       AND dispatch_generation = p_dispatch_generation
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'worker environment lease owner mismatch' USING ERRCODE = '42501';
    END IF;

    IF p_action = 'attach_resource' THEN
        IF v_lease.state <> 'provisioning'
           OR p_resource_kind IS NULL
           OR p_resource_kind NOT IN ('workspace', 'terminal', 'browser')
           OR btrim(COALESCE(p_provider, '')) = '' OR length(p_provider) > 128
           OR p_ref_envelope IS NULL OR p_ref_envelope NOT LIKE 'enc:v2:%'
           OR p_ref_digest IS NULL OR p_ref_digest !~ '^sha256:[0-9a-f]{64}$' THEN
            RAISE EXCEPTION 'worker environment resource attachment is invalid or lease is fenced';
        END IF;
        IF p_resource_kind = 'workspace' THEN
            v_existing_provider := v_lease.workspace_provider;
            v_existing_digest := v_lease.workspace_ref_digest;
            IF v_existing_digest IS NOT NULL THEN
                IF v_existing_provider = p_provider AND v_existing_digest = p_ref_digest THEN
                    RETURN p_lease_id;
                END IF;
                RAISE EXCEPTION 'resource attachment conflicts with an existing workspace' USING ERRCODE = '23505';
            END IF;
            UPDATE public.company_worker_environment_leases
               SET workspace_provider = p_provider, workspace_ref_envelope = p_ref_envelope,
                   workspace_ref_digest = p_ref_digest, updated_at = clock_timestamp(),
                   heartbeat_at = clock_timestamp()
             WHERE lease_id = p_lease_id AND (workspace_ref_digest IS NULL OR
                   (workspace_provider = p_provider AND workspace_ref_digest = p_ref_digest));
        ELSIF p_resource_kind = 'terminal' THEN
            v_existing_provider := v_lease.terminal_provider;
            v_existing_digest := v_lease.terminal_ref_digest;
            IF v_existing_digest IS NOT NULL THEN
                IF v_existing_provider = p_provider AND v_existing_digest = p_ref_digest THEN
                    RETURN p_lease_id;
                END IF;
                RAISE EXCEPTION 'resource attachment conflicts with an existing terminal' USING ERRCODE = '23505';
            END IF;
            UPDATE public.company_worker_environment_leases
               SET terminal_provider = p_provider, terminal_ref_envelope = p_ref_envelope,
                   terminal_ref_digest = p_ref_digest, updated_at = clock_timestamp(),
                   heartbeat_at = clock_timestamp()
             WHERE lease_id = p_lease_id AND (terminal_ref_digest IS NULL OR
                   (terminal_provider = p_provider AND terminal_ref_digest = p_ref_digest));
        ELSE
            v_existing_provider := v_lease.browser_provider;
            v_existing_digest := v_lease.browser_ref_digest;
            IF v_existing_digest IS NOT NULL THEN
                IF v_existing_provider = p_provider AND v_existing_digest = p_ref_digest THEN
                    RETURN p_lease_id;
                END IF;
                RAISE EXCEPTION 'resource attachment conflicts with an existing browser' USING ERRCODE = '23505';
            END IF;
            UPDATE public.company_worker_environment_leases
               SET browser_provider = p_provider, browser_ref_envelope = p_ref_envelope,
                   browser_ref_digest = p_ref_digest, updated_at = clock_timestamp(),
                   heartbeat_at = clock_timestamp()
             WHERE lease_id = p_lease_id AND (browser_ref_digest IS NULL OR
                   (browser_provider = p_provider AND browser_ref_digest = p_ref_digest));
        END IF;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'resource attachment conflicts with an existing lease resource' USING ERRCODE = '23505';
        END IF;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'resource_attached',
            jsonb_build_object('kind', p_resource_kind, 'provider', p_provider,
                'ref_digest', p_ref_digest)
        );
        RETURN p_lease_id;
    ELSIF p_action = 'activate' THEN
        IF v_lease.state <> 'provisioning'
           OR v_lease.workspace_ref_digest IS NULL
           OR v_lease.terminal_ref_digest IS NULL
           OR v_lease.browser_ref_digest IS NULL THEN
            RAISE EXCEPTION 'lease requires workspace, terminal, and browser resources before activation';
        END IF;
        UPDATE public.company_worker_environment_leases
           SET state = 'active', updated_at = clock_timestamp(), heartbeat_at = clock_timestamp()
         WHERE lease_id = p_lease_id;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'activated',
            jsonb_build_object('resource_kinds', jsonb_build_array('workspace','terminal','browser'),
                'tool_allowlist_digest', v_lease.tool_allowlist_digest)
        );
    ELSIF p_action = 'begin_cleanup' THEN
        IF v_lease.state NOT IN ('provisioning', 'active', 'failed')
           OR btrim(COALESCE(p_terminal_reason, '')) = '' THEN
            RAISE EXCEPTION 'lease cleanup transition is invalid';
        END IF;
        UPDATE public.company_worker_environment_leases
           SET state = 'cleanup_pending', terminal_reason = left(p_terminal_reason, 160),
               updated_at = clock_timestamp(), heartbeat_at = clock_timestamp()
         WHERE lease_id = p_lease_id;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'cleanup_started',
            jsonb_build_object('reason', left(p_terminal_reason, 160))
        );
    ELSIF p_action = 'cleanup_retry_required' THEN
        IF v_lease.state <> 'cleanup_pending'
           OR btrim(COALESCE(p_terminal_reason, '')) = '' THEN
            RAISE EXCEPTION 'lease cleanup retry transition is invalid';
        END IF;
        UPDATE public.company_worker_environment_leases
           SET updated_at = clock_timestamp(), heartbeat_at = clock_timestamp(),
               terminal_reason = left(p_terminal_reason, 160)
         WHERE lease_id = p_lease_id;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'cleanup_retry_required',
            jsonb_build_object('reason', left(p_terminal_reason, 160))
        );
    ELSIF p_action = 'finish_cleanup' THEN
        IF v_lease.state <> 'cleanup_pending' THEN
            RAISE EXCEPTION 'only a cleanup-pending lease can be released';
        END IF;
        UPDATE public.company_worker_environment_leases
           SET state = 'released',
               workspace_provider = NULL, workspace_ref_envelope = NULL, workspace_ref_digest = NULL,
               terminal_provider = NULL, terminal_ref_envelope = NULL, terminal_ref_digest = NULL,
               browser_provider = NULL, browser_ref_envelope = NULL, browser_ref_digest = NULL,
               updated_at = clock_timestamp(), heartbeat_at = clock_timestamp()
         WHERE lease_id = p_lease_id;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'released',
            jsonb_build_object('workspace_ref_digest', v_lease.workspace_ref_digest,
                'terminal_ref_digest', v_lease.terminal_ref_digest,
                'browser_ref_digest', v_lease.browser_ref_digest)
        );
    ELSIF p_action = 'fail' THEN
        IF v_lease.state <> 'provisioning'
           OR btrim(COALESCE(p_terminal_reason, '')) = '' THEN
            RAISE EXCEPTION 'lease failure transition is invalid';
        END IF;
        UPDATE public.company_worker_environment_leases
           SET state = 'failed', terminal_reason = left(p_terminal_reason, 160),
               updated_at = clock_timestamp(), heartbeat_at = clock_timestamp()
         WHERE lease_id = p_lease_id;
        PERFORM public.company_worker_environment_lease_event_append(
            p_company_id, p_lease_id, 'failed',
            jsonb_build_object('reason', left(p_terminal_reason, 160))
        );
    ELSE
        RAISE EXCEPTION 'unsupported worker environment lease action';
    END IF;
    RETURN p_lease_id;
END;
$$;
