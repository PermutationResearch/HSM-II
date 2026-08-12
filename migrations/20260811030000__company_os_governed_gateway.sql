-- Company OS-governed messaging gateway. Platform SDKs transport bytes;
-- these tables own tenant identity, task/thread mapping, policy, and receipts.

CREATE TABLE public.company_gateway_threads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    platform TEXT NOT NULL,
    external_workspace_id TEXT NOT NULL,
    external_thread_id TEXT NOT NULL,
    task_id UUID NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT company_gateway_threads_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES public.tasks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_gateway_threads_platform_chk
        CHECK (platform IN ('telegram','discord','slack','email','browser','web')),
    CONSTRAINT company_gateway_threads_status_chk
        CHECK (status IN ('active','archived')),
    CONSTRAINT company_gateway_threads_external_key
        UNIQUE (company_id, platform, external_workspace_id, external_thread_id),
    CONSTRAINT company_gateway_threads_company_id_id_key UNIQUE (company_id, id)
);

CREATE TABLE public.company_gateway_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id UUID NOT NULL,
    task_id UUID NOT NULL,
    connector_id UUID NOT NULL,
    platform TEXT NOT NULL,
    external_workspace_id TEXT NOT NULL,
    external_thread_id TEXT NOT NULL,
    body TEXT NOT NULL,
    artifact_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
    idempotency_key TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    claimed_by TEXT,
    claim_token UUID,
    external_message_id TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    claimed_at TIMESTAMPTZ,
    delivered_at TIMESTAMPTZ,
    last_error TEXT,
    CONSTRAINT company_gateway_outbox_thread_fk
        FOREIGN KEY (company_id, thread_id) REFERENCES public.company_gateway_threads(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_gateway_outbox_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES public.tasks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_gateway_outbox_connector_fk
        FOREIGN KEY (company_id, connector_id) REFERENCES public.company_connectors(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_gateway_outbox_platform_chk
        CHECK (platform IN ('telegram','discord','slack','email','browser','web')),
    CONSTRAINT company_gateway_outbox_status_chk
        CHECK (status IN ('queued','claimed','delivered','failed')),
    CONSTRAINT company_gateway_outbox_artifacts_chk CHECK (jsonb_typeof(artifact_refs) = 'array'),
    CONSTRAINT company_gateway_outbox_idempotency_key UNIQUE (company_id, idempotency_key),
    CONSTRAINT company_gateway_outbox_claim_chk CHECK (
        (status = 'queued' AND claimed_by IS NULL AND claim_token IS NULL AND claimed_at IS NULL)
        OR (status IN ('claimed','delivered','failed') AND claimed_by IS NOT NULL AND claim_token IS NOT NULL AND claimed_at IS NOT NULL)
    )
);

CREATE INDEX company_gateway_outbox_pending_idx
    ON public.company_gateway_outbox(company_id, status, created_at);

CREATE TABLE public.company_gateway_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id UUID NOT NULL,
    task_id UUID NOT NULL,
    direction TEXT NOT NULL,
    event_type TEXT NOT NULL,
    platform TEXT NOT NULL,
    external_message_id TEXT,
    idempotency_key TEXT NOT NULL,
    actor TEXT NOT NULL,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    policy_decision JSONB NOT NULL DEFAULT '{}'::jsonb,
    artifact_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
    receipt_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT company_gateway_events_thread_fk
        FOREIGN KEY (company_id, thread_id) REFERENCES public.company_gateway_threads(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_gateway_events_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES public.tasks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_gateway_events_direction_chk CHECK (direction IN ('inbound','outbound')),
    CONSTRAINT company_gateway_events_platform_chk
        CHECK (platform IN ('telegram','discord','slack','email','browser','web')),
    CONSTRAINT company_gateway_events_json_chk CHECK (
        jsonb_typeof(payload) = 'object'
        AND jsonb_typeof(policy_decision) = 'object'
        AND jsonb_typeof(artifact_refs) IN ('array','object')
    ),
    CONSTRAINT company_gateway_events_idempotency_key UNIQUE (company_id, idempotency_key)
);

CREATE INDEX company_gateway_events_thread_idx
    ON public.company_gateway_events(company_id, thread_id, created_at);
CREATE INDEX company_gateway_events_task_idx
    ON public.company_gateway_events(company_id, task_id, created_at);

CREATE OR REPLACE FUNCTION public.company_gateway_events_append_only()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION USING
        ERRCODE = '55000',
        MESSAGE = 'company_gateway_events is append-only';
END;
$$;

CREATE TRIGGER company_gateway_events_append_only
BEFORE UPDATE OR DELETE ON public.company_gateway_events
FOR EACH ROW EXECUTE FUNCTION public.company_gateway_events_append_only();

ALTER TABLE public.company_gateway_threads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_gateway_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_gateway_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_gateway_threads FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_gateway_outbox FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_gateway_events FORCE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON public.company_gateway_threads
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON public.company_gateway_outbox
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON public.company_gateway_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

COMMENT ON TABLE public.company_gateway_events IS
    'Append-only Company OS gateway transcript and side-effect receipt ledger.';
COMMENT ON TABLE public.company_gateway_outbox IS
    'Governed outbound projection. Every state transition has a matching company_gateway_events row and governance receipt.';
