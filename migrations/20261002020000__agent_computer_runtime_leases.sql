-- One durable, run-owned lease binds a bot identity to its workspace,
-- terminal, browser, and admitted Executor tool set. Provider handles are
-- encrypted envelopes; credentials and raw handles never enter receipts.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_agents_company_id_id
    ON public.company_agents(company_id, id);

CREATE TABLE public.company_worker_environment_leases (
    lease_id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    company_agent_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    dispatch_generation UUID NOT NULL,
    state TEXT NOT NULL DEFAULT 'provisioning',
    workspace_provider TEXT,
    workspace_ref_envelope TEXT,
    workspace_ref_digest TEXT,
    terminal_provider TEXT,
    terminal_ref_envelope TEXT,
    terminal_ref_digest TEXT,
    browser_provider TEXT,
    browser_ref_envelope TEXT,
    browser_ref_digest TEXT,
    tool_allowlist_digest TEXT NOT NULL,
    policy_revision TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    heartbeat_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    terminal_reason TEXT,
    CONSTRAINT company_worker_environment_lease_agent_fk
        FOREIGN KEY (company_id, company_agent_id)
        REFERENCES public.company_agents(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_worker_environment_lease_run_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_worker_environment_lease_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_worker_environment_lease_run_uq UNIQUE (company_id, run_id),
    CONSTRAINT company_worker_environment_lease_company_id_uq UNIQUE (company_id, lease_id),
    CONSTRAINT company_worker_environment_lease_state_ck CHECK (
        state IN ('provisioning', 'active', 'cleanup_pending', 'released', 'failed')
    ),
    CONSTRAINT company_worker_environment_lease_digest_ck CHECK (
        tool_allowlist_digest ~ '^sha256:[0-9a-f]{64}$'
        AND (workspace_ref_digest IS NULL OR workspace_ref_digest ~ '^sha256:[0-9a-f]{64}$')
        AND (terminal_ref_digest IS NULL OR terminal_ref_digest ~ '^sha256:[0-9a-f]{64}$')
        AND (browser_ref_digest IS NULL OR browser_ref_digest ~ '^sha256:[0-9a-f]{64}$')
    ),
    CONSTRAINT company_worker_environment_lease_resource_pair_ck CHECK (
        (workspace_provider IS NULL) = (workspace_ref_envelope IS NULL)
        AND (workspace_provider IS NULL) = (workspace_ref_digest IS NULL)
        AND (terminal_provider IS NULL) = (terminal_ref_envelope IS NULL)
        AND (terminal_provider IS NULL) = (terminal_ref_digest IS NULL)
        AND (browser_provider IS NULL) = (browser_ref_envelope IS NULL)
        AND (browser_provider IS NULL) = (browser_ref_digest IS NULL)
    ),
    CONSTRAINT company_worker_environment_lease_envelope_ck CHECK (
        (workspace_ref_envelope IS NULL OR workspace_ref_envelope LIKE 'enc:v2:%')
        AND (terminal_ref_envelope IS NULL OR terminal_ref_envelope LIKE 'enc:v2:%')
        AND (browser_ref_envelope IS NULL OR browser_ref_envelope LIKE 'enc:v2:%')
    ),
    CONSTRAINT company_worker_environment_lease_policy_ck CHECK (
        policy_revision <> '' AND length(policy_revision) <= 256
    ),
    CONSTRAINT company_worker_environment_lease_terminal_ck CHECK (
        (state NOT IN ('cleanup_pending', 'released', 'failed') OR terminal_reason IS NOT NULL)
    )
);

CREATE INDEX company_worker_environment_leases_active_idx
    ON public.company_worker_environment_leases(company_id, company_agent_id, updated_at DESC)
    WHERE state IN ('provisioning', 'active', 'cleanup_pending');

CREATE TABLE public.company_worker_environment_lease_events (
    company_id UUID NOT NULL,
    lease_id UUID NOT NULL,
    sequence BIGINT NOT NULL,
    event_type TEXT NOT NULL,
    evidence JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, lease_id, sequence),
    FOREIGN KEY (company_id, lease_id)
        REFERENCES public.company_worker_environment_leases(company_id, lease_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_worker_environment_lease_event_type_ck CHECK (
        event_type IN (
            'acquired', 'resource_attached', 'activated', 'cleanup_started',
            'cleanup_retry_required', 'released', 'failed'
        )
    ),
    CONSTRAINT company_worker_environment_lease_event_evidence_ck CHECK (
        jsonb_typeof(evidence) = 'object'
    )
);

ALTER TABLE public.company_worker_environment_leases ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_worker_environment_leases FORCE ROW LEVEL SECURITY;
CREATE POLICY company_worker_environment_leases_tenant_isolation
    ON public.company_worker_environment_leases
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.company_worker_environment_lease_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_worker_environment_lease_events FORCE ROW LEVEL SECURITY;
CREATE POLICY company_worker_environment_lease_events_tenant_isolation
    ON public.company_worker_environment_lease_events
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_direct_dml_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF current_user NOT IN ('hsm_company_migration_owner', 'hsm_admin') THEN
        RAISE EXCEPTION 'worker environment leases are writable only through their guarded routines'
            USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_direct_dml_guard() FROM PUBLIC;

CREATE TRIGGER company_worker_environment_lease_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON public.company_worker_environment_leases
    FOR EACH ROW EXECUTE FUNCTION public.company_worker_environment_lease_direct_dml_guard();
CREATE TRIGGER company_worker_environment_lease_event_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON public.company_worker_environment_lease_events
    FOR EACH ROW EXECUTE FUNCTION public.company_worker_environment_lease_direct_dml_guard();

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_event_append(
    p_company_id UUID, p_lease_id UUID, p_event_type TEXT, p_evidence JSONB
) RETURNS BIGINT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_sequence BIGINT;
BEGIN
    IF p_company_id IS DISTINCT FROM public.app_current_company_id() THEN
        RAISE EXCEPTION 'worker environment lease company context mismatch' USING ERRCODE = '42501';
    END IF;
    SELECT COALESCE(MAX(sequence), 0) + 1 INTO v_sequence
      FROM public.company_worker_environment_lease_events
     WHERE company_id = p_company_id AND lease_id = p_lease_id;
    INSERT INTO public.company_worker_environment_lease_events(
        company_id, lease_id, sequence, event_type, evidence
    ) VALUES (p_company_id, p_lease_id, v_sequence, p_event_type, COALESCE(p_evidence, '{}'::jsonb));
    RETURN v_sequence;
END;
$$;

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
    v_run_agent UUID;
    v_run_task UUID;
    v_run_status TEXT;
    v_lease_id UUID;
    v_existing_provider TEXT;
    v_existing_digest TEXT;
    v_existing_state TEXT;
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
        SELECT company_agent_id, task_id, status
          INTO v_run_agent, v_run_task, v_run_status
          FROM public.agent_runs_stored
         WHERE company_id = p_company_id AND id = p_run_id
           AND meta->>'dispatch_generation' = p_dispatch_generation::text
         FOR UPDATE;
        IF NOT FOUND OR v_run_agent IS DISTINCT FROM p_company_agent_id
           OR v_run_task IS DISTINCT FROM p_task_id OR v_run_status <> 'running' THEN
            RAISE EXCEPTION 'lease acquisition requires the exact active bot run' USING ERRCODE = '42501';
        END IF;
        INSERT INTO public.company_worker_environment_leases(
            company_id, company_agent_id, task_id, run_id, dispatch_generation,
            tool_allowlist_digest, policy_revision
        ) VALUES (
            p_company_id, p_company_agent_id, p_task_id, p_run_id, p_dispatch_generation,
            p_tool_allowlist_digest, p_policy_revision
        ) ON CONFLICT (company_id, run_id) DO NOTHING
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
        SELECT lease_id, company_agent_id, task_id, dispatch_generation,
               tool_allowlist_digest, policy_revision, state
          INTO v_lease_id, v_lease.company_agent_id, v_lease.task_id,
               v_lease.dispatch_generation,
               v_lease.tool_allowlist_digest, v_lease.policy_revision, v_existing_state
          FROM public.company_worker_environment_leases
         WHERE company_id = p_company_id AND run_id = p_run_id
         FOR UPDATE;
        IF v_lease.company_agent_id IS DISTINCT FROM p_company_agent_id
           OR v_lease.task_id IS DISTINCT FROM p_task_id
           OR v_lease.dispatch_generation IS DISTINCT FROM p_dispatch_generation
           OR v_lease.tool_allowlist_digest IS DISTINCT FROM p_tool_allowlist_digest
           OR v_lease.policy_revision IS DISTINCT FROM p_policy_revision
           OR v_existing_state NOT IN ('provisioning', 'active') THEN
            RAISE EXCEPTION 'existing lease does not match the requested bot run contract' USING ERRCODE = '23505';
        END IF;
        RETURN v_lease_id;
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

ALTER FUNCTION public.company_worker_environment_lease_event_append(UUID, UUID, TEXT, JSONB)
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_worker_environment_lease_transition(
    TEXT, UUID, UUID, UUID, UUID, UUID, UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT
) OWNER TO hsm_company_migration_owner;

GRANT SELECT ON public.agent_runs_stored, public.company_agents TO hsm_company_migration_owner;
GRANT SELECT, INSERT, UPDATE ON public.company_worker_environment_leases,
    public.company_worker_environment_lease_events TO hsm_company_migration_owner;
REVOKE ALL ON public.company_worker_environment_leases,
    public.company_worker_environment_lease_events FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_event_append(UUID, UUID, TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_transition(
    TEXT, UUID, UUID, UUID, UUID, UUID, UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_worker_environment_leases TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_worker_environment_lease_transition(
            TEXT, UUID, UUID, UUID, UUID, UUID, UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT
        ) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_worker_environment_leases,
            public.company_worker_environment_lease_events TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_worker_environment_leases,
            public.company_worker_environment_lease_events TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_worker_environment_leases,
            public.company_worker_environment_lease_events TO hsm_admin;
    END IF;
END
$$;
