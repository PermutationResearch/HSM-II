-- Bind governed subagent spawns to immutable, non-replayable human approval
-- evidence and make desktop turn receipts retry-safe.

ALTER TABLE public.company_os_subagent_spawns
    ADD COLUMN IF NOT EXISTS approval_event_id UUID
        REFERENCES public.hitl_override_events(id) ON DELETE RESTRICT;

COMMENT ON COLUMN public.company_os_subagent_spawns.approval_event_id IS
    'Immutable HITL override event authorizing this exact parent/role/directive/spawn key; NULL only when the commissioned RuntimePolicy does not require approval.';

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_os_subagent_spawns_approval_event
    ON public.company_os_subagent_spawns(approval_event_id)
    WHERE approval_event_id IS NOT NULL;

-- The HTTP append contract stores a bounded idempotency key in the immutable
-- payload.  A run-scoped expression index keeps retry handling additive: old
-- rows and producers require no column rewrite, while duplicate turn retries
-- cannot allocate a second event sequence.
ALTER TABLE public.run_execution_events
    DROP CONSTRAINT IF EXISTS run_execution_events_idempotency_key_chk;
ALTER TABLE public.run_execution_events
    ADD CONSTRAINT run_execution_events_idempotency_key_chk CHECK (
        NOT (payload ? 'idempotency_key')
        OR payload->>'idempotency_key' ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,255}$'
    );

CREATE UNIQUE INDEX IF NOT EXISTS uq_run_execution_events_idempotency
    ON public.run_execution_events(company_id, run_id, (payload->>'idempotency_key'))
    WHERE payload ? 'idempotency_key';
