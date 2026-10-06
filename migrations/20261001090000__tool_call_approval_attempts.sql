-- A generic ToolRegistry effect cannot share the approval transaction: the
-- Tool trait may call an external service. Record the exact one-shot claim
-- immediately before dispatch and settle it after the call. A claimed row
-- without settlement requires reconciliation; it never reopens the grant.
CREATE TABLE public.company_tool_call_approval_attempts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    approval_request_id UUID NOT NULL,
    run_id UUID NOT NULL,
    task_id UUID,
    call_id TEXT NOT NULL CHECK (octet_length(call_id) BETWEEN 1 AND 512),
    approval_key TEXT NOT NULL CHECK (approval_key ~ '^approval:v1:[0-9a-f]{64}$'),
    tool_name TEXT NOT NULL CHECK (octet_length(tool_name) BETWEEN 1 AND 256),
    idempotency_digest TEXT CHECK (idempotency_digest ~ '^sha256:[0-9a-f]{64}$'),
    status TEXT NOT NULL DEFAULT 'claimed'
        CHECK (status IN ('claimed','succeeded','failed_read_only','requires_reconciliation')),
    claimed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    settled_at TIMESTAMPTZ,
    claim_receipt_id UUID NOT NULL,
    settlement_receipt_id UUID,
    UNIQUE (company_id, approval_request_id),
    FOREIGN KEY (company_id, approval_request_id)
        REFERENCES public.company_approval_requests(company_id, id),
    FOREIGN KEY (company_id, claim_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    FOREIGN KEY (company_id, settlement_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CHECK ((status = 'claimed' AND settled_at IS NULL AND settlement_receipt_id IS NULL)
        OR (status <> 'claimed' AND settled_at IS NOT NULL AND settlement_receipt_id IS NOT NULL))
);

CREATE INDEX company_tool_call_approval_attempts_run
    ON public.company_tool_call_approval_attempts(company_id, run_id, claimed_at DESC);

ALTER TABLE public.company_tool_call_approval_attempts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_tool_call_approval_attempts FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_tool_call_approval_attempts
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_tool_call_approval_attempts FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_tool_call_approval_attempts TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_tool_call_approval_attempts TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_tool_call_approval_attempts TO hsm_admin;
    END IF;
END
$$;

COMMENT ON TABLE public.company_tool_call_approval_attempts IS
    'One-shot generic tool effect claims. Claimed without settlement is ambiguous and requires reconciliation, never automatic replay.';
