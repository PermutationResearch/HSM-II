-- Agent instance shape: per-agent alarms, schedule rules compiled from the
-- company workspace's schedule.yaml, and an approval-gated outbound email
-- outbox that an external MailOps worker drains.
--
-- Waking an agent creates an open task it owns; the canonical frontier
-- dispatcher turns that task into a run. Nothing here starts a run directly.

CREATE TABLE public.company_agent_wakes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    company_agent_id UUID NOT NULL,
    wake_at TIMESTAMPTZ NOT NULL,
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 4000),
    source TEXT NOT NULL CHECK (source IN ('self', 'message', 'schedule', 'operator')),
    source_ref TEXT CHECK (source_ref IS NULL OR char_length(source_ref) BETWEEN 1 AND 300),
    idempotency_key TEXT NOT NULL CHECK (char_length(idempotency_key) BETWEEN 1 AND 300),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'fired', 'cancelled')),
    fired_task_id UUID,
    created_by TEXT NOT NULL CHECK (char_length(created_by) BETWEEN 1 AND 300),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    fired_at TIMESTAMPTZ,
    FOREIGN KEY (company_id, company_agent_id)
        REFERENCES public.company_agents(company_id, id) ON DELETE CASCADE,
    UNIQUE (company_id, idempotency_key),
    CHECK ((status = 'fired') = (fired_at IS NOT NULL AND fired_task_id IS NOT NULL))
);
CREATE INDEX company_agent_wakes_due_idx
    ON public.company_agent_wakes(wake_at) WHERE status = 'pending';
CREATE INDEX company_agent_wakes_agent_idx
    ON public.company_agent_wakes(company_id, company_agent_id, created_at DESC);

CREATE TABLE public.company_agent_schedule_rules (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    rule_id TEXT NOT NULL CHECK (rule_id ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    company_agent_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('cron', 'once', 'on')),
    spec TEXT NOT NULL CHECK (char_length(spec) BETWEEN 1 AND 200),
    prompt TEXT NOT NULL CHECK (char_length(prompt) BETWEEN 1 AND 4000),
    active BOOLEAN NOT NULL DEFAULT true,
    source_blob TEXT NOT NULL CHECK (source_blob ~ '^[0-9a-f]{40,64}$'),
    watermark TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    last_fired_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, rule_id),
    FOREIGN KEY (company_id, company_agent_id)
        REFERENCES public.company_agents(company_id, id) ON DELETE CASCADE
);
CREATE INDEX company_agent_schedule_rules_active_idx
    ON public.company_agent_schedule_rules(company_id) WHERE active;

-- Last schedule.yaml blob the compiler saw for a company, and its verdict. A
-- rejected blob leaves the previously compiled rules in force.
CREATE TABLE public.company_workspace_schedule_state (
    company_id UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE,
    source_blob TEXT CHECK (source_blob IS NULL OR source_blob ~ '^[0-9a-f]{40,64}$'),
    outcome TEXT NOT NULL CHECK (outcome IN ('compiled', 'rejected', 'absent')),
    error TEXT CHECK (error IS NULL OR char_length(error) BETWEEN 1 AND 2000),
    rule_count INTEGER NOT NULL DEFAULT 0 CHECK (rule_count >= 0),
    compiled_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

-- Approved outbound email. Company OS never transmits: an external MailOps
-- worker claims a queued row, sends it, and is the only writer of 'sent'.
CREATE TABLE public.company_outbound_email (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    requested_by TEXT NOT NULL CHECK (char_length(requested_by) BETWEEN 1 AND 300),
    customer_id UUID,
    to_address TEXT NOT NULL CHECK (char_length(to_address) BETWEEN 3 AND 320),
    subject TEXT NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 500),
    body TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 16384),
    approval_key TEXT NOT NULL CHECK (approval_key ~ '^approval:v1:[0-9a-f]{64}$'),
    approval_request_id UUID NOT NULL,
    approved_by TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'claimed', 'sent', 'failed')),
    claimed_by TEXT,
    claim_expires_at TIMESTAMPTZ,
    provider_message_id TEXT CHECK (provider_message_id IS NULL OR char_length(provider_message_id) BETWEEN 1 AND 500),
    failure TEXT CHECK (failure IS NULL OR char_length(failure) BETWEEN 1 AND 2000),
    sent_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, approval_request_id),
    FOREIGN KEY (customer_id) REFERENCES public.company_customers(id) ON DELETE SET NULL,
    CHECK ((status = 'sent') = (sent_at IS NOT NULL)),
    CHECK ((status = 'claimed') = (claimed_by IS NOT NULL AND claim_expires_at IS NOT NULL))
);
CREATE INDEX company_outbound_email_approval_key_idx
    ON public.company_outbound_email(company_id, approval_key, created_at DESC);
CREATE INDEX company_outbound_email_queue_idx
    ON public.company_outbound_email(company_id, created_at) WHERE status IN ('queued', 'claimed');

DO $$
DECLARE t TEXT;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'company_agent_wakes',
        'company_agent_schedule_rules',
        'company_workspace_schedule_state',
        'company_outbound_email'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY %I ON public.%I USING (company_id = public.app_current_company_id()) '
            'WITH CHECK (company_id = public.app_current_company_id())',
            t || '_tenant', t);
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC', t);
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
            EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON public.%I TO hsm_company_runtime', t);
        END IF;
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
            EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly', t);
        END IF;
    END LOOP;
END $$;

-- Cross-tenant discovery for the automation tick: which companies have an
-- alarm or a time rule that may be due. Returns ids only; the caller opens a
-- tenant transaction per company to read and fire anything.
CREATE OR REPLACE FUNCTION public.company_agent_instance_due_companies(p_limit INTEGER)
RETURNS SETOF UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF NOT (pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = session_user AND rolsuper)) THEN
        RAISE EXCEPTION 'runtime capability required' USING ERRCODE = '42501';
    END IF;
    RETURN QUERY
        SELECT due.company_id FROM (
            SELECT w.company_id FROM public.company_agent_wakes w
             WHERE w.status = 'pending' AND w.wake_at <= clock_timestamp()
            UNION
            SELECT r.company_id FROM public.company_agent_schedule_rules r
             WHERE r.active AND r.kind IN ('cron', 'once')
        ) due
        LIMIT GREATEST(1, LEAST(COALESCE(p_limit, 50), 500));
END
$$;
REVOKE ALL ON FUNCTION public.company_agent_instance_due_companies(INTEGER) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_agent_instance_due_companies(INTEGER) TO hsm_company_runtime;
    END IF;
END $$;
