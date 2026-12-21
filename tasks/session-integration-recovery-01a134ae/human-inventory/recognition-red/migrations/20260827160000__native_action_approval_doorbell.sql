-- One-shot human approval doorbell for governed native actions (hsm-denial-one-shot-grant-dwsc).
--
-- A require_approval authorization durably records a pending approval request
-- keyed to the exact semantic action; an operator decision mints a one-shot
-- grant; the next identical authorization consumes it atomically. Consumption
-- is a terminal state so a grant can never admit twice.

ALTER TABLE company_approval_requests
    DROP CONSTRAINT IF EXISTS company_approval_requests_status_check;
ALTER TABLE company_approval_requests
    ADD CONSTRAINT company_approval_requests_status_check
    CHECK (status IN ('pending','approved','rejected','expired','consumed'));

ALTER TABLE company_approval_requests
    ADD COLUMN IF NOT EXISTS consumed_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS consumed_receipt_id UUID;

-- At most one live doorbell per exact semantic action per company; rejected,
-- expired, and consumed rows never block a fresh request.
CREATE UNIQUE INDEX IF NOT EXISTS idx_company_approval_requests_native_action_live
    ON company_approval_requests (company_id, subject_id)
    WHERE action_type = 'native_action' AND status IN ('pending','approved');
