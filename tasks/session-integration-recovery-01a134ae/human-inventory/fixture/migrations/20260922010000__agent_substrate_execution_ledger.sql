-- Company OS authority and recovery ledger for the optional Agent Substrate
-- execution backend. Agent Substrate owns remote compute only; these tables
-- retain tenant/run ownership, effect intent, process inventory, and replay
-- blocking inside Company OS.

CREATE TABLE public.company_agent_substrate_environments (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    environment_id TEXT NOT NULL,
    remote_status TEXT NOT NULL DEFAULT 'unknown',
    reconciliation_required BOOLEAN NOT NULL DEFAULT FALSE,
    last_operation_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, task_id, run_id),
    UNIQUE (company_id, environment_id),
    CONSTRAINT company_agent_substrate_environment_id_chk CHECK (
        environment_id ~ '^hsm-[0-9a-f]{48}$'
    ),
    CONSTRAINT company_agent_substrate_environment_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_agent_substrate_environment_run_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, task_id, id) ON DELETE CASCADE
);

CREATE TABLE public.company_agent_substrate_operations (
    company_id UUID NOT NULL,
    id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    call_id TEXT NOT NULL,
    action TEXT NOT NULL,
    request_digest CHAR(64) NOT NULL,
    target JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, task_id, run_id, call_id),
    CONSTRAINT company_agent_substrate_operation_call_chk CHECK (
        char_length(btrim(call_id)) BETWEEN 1 AND 512
    ),
    CONSTRAINT company_agent_substrate_operation_action_chk CHECK (
        action IN ('create','suspend','delete','write','shell','process.kill')
    ),
    CONSTRAINT company_agent_substrate_operation_digest_chk CHECK (
        request_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_agent_substrate_operation_target_chk CHECK (
        jsonb_typeof(target) = 'object'
    ),
    CONSTRAINT company_agent_substrate_operation_environment_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES public.company_agent_substrate_environments(company_id, task_id, run_id)
        ON DELETE CASCADE
);

ALTER TABLE public.company_agent_substrate_environments
    ADD CONSTRAINT company_agent_substrate_environment_last_operation_fk
    FOREIGN KEY (company_id, last_operation_id)
    REFERENCES public.company_agent_substrate_operations(company_id, id)
    DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE public.company_agent_substrate_operation_events (
    company_id UUID NOT NULL,
    operation_id UUID NOT NULL,
    sequence BIGINT NOT NULL,
    state TEXT NOT NULL,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, operation_id, sequence),
    CONSTRAINT company_agent_substrate_operation_event_sequence_chk CHECK (sequence > 0),
    CONSTRAINT company_agent_substrate_operation_event_state_chk CHECK (
        state IN ('prepared','applied','failed','reconciliation_required','reconciled','refused')
    ),
    CONSTRAINT company_agent_substrate_operation_event_detail_chk CHECK (
        jsonb_typeof(detail) = 'object'
    ),
    CONSTRAINT company_agent_substrate_operation_event_operation_fk
        FOREIGN KEY (company_id, operation_id)
        REFERENCES public.company_agent_substrate_operations(company_id, id)
        ON DELETE CASCADE
);

CREATE INDEX company_agent_substrate_operation_events_latest_idx
    ON public.company_agent_substrate_operation_events(company_id, operation_id, sequence DESC);

CREATE TABLE public.company_agent_substrate_processes (
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    process_id TEXT NOT NULL,
    launch_operation_id UUID NOT NULL,
    remote_status TEXT NOT NULL DEFAULT 'running',
    exit_code INTEGER,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    observed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, task_id, run_id, process_id),
    CONSTRAINT company_agent_substrate_process_id_chk CHECK (
        char_length(btrim(process_id)) BETWEEN 1 AND 256
    ),
    CONSTRAINT company_agent_substrate_process_status_chk CHECK (
        remote_status IN ('unspecified','running','completed','failed','terminated','unknown')
    ),
    CONSTRAINT company_agent_substrate_process_environment_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES public.company_agent_substrate_environments(company_id, task_id, run_id)
        ON DELETE CASCADE,
    CONSTRAINT company_agent_substrate_process_operation_fk
        FOREIGN KEY (company_id, launch_operation_id)
        REFERENCES public.company_agent_substrate_operations(company_id, id)
        ON DELETE CASCADE
);

CREATE INDEX company_agent_substrate_processes_active_idx
    ON public.company_agent_substrate_processes(company_id, task_id, run_id, observed_at)
    WHERE remote_status IN ('unspecified','running','unknown');

CREATE OR REPLACE FUNCTION public.company_agent_substrate_operation_events_append_only()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    -- Tenant/task/run deletion reaches this table through foreign-key cascade.
    -- Permit that parent-owned lifecycle while refusing direct mutation of the
    -- evidence ledger.
    IF TG_OP = 'DELETE' AND pg_trigger_depth() > 1 THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'Agent Substrate operation events are append-only';
END
$$;

CREATE TRIGGER company_agent_substrate_operation_events_no_update
    BEFORE UPDATE OR DELETE ON public.company_agent_substrate_operation_events
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_substrate_operation_events_append_only();
