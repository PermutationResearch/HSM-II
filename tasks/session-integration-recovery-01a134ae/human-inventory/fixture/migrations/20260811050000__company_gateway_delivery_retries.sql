ALTER TABLE public.company_gateway_outbox
    ADD COLUMN attempt_count INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN max_attempts INTEGER NOT NULL DEFAULT 5,
    ADD COLUMN next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    ADD COLUMN claim_expires_at TIMESTAMPTZ;

ALTER TABLE public.company_gateway_outbox
    ADD CONSTRAINT company_gateway_outbox_attempts_chk
        CHECK (attempt_count >= 0 AND max_attempts BETWEEN 1 AND 20 AND attempt_count <= max_attempts),
    ADD CONSTRAINT company_gateway_outbox_claim_expiry_chk CHECK (
        (status = 'queued' AND claim_expires_at IS NULL)
        OR (status IN ('claimed','delivered','failed') AND claim_expires_at IS NOT NULL)
    );

DROP INDEX public.company_gateway_outbox_pending_idx;
CREATE INDEX company_gateway_outbox_pending_idx
    ON public.company_gateway_outbox(company_id, status, next_attempt_at, created_at);

COMMENT ON COLUMN public.company_gateway_outbox.claim_expires_at IS
    'Lease deadline after which another governed transport worker may reclaim an abandoned send.';
COMMENT ON COLUMN public.company_gateway_outbox.next_attempt_at IS
    'Earliest time a retry-scheduled row may be claimed again.';
