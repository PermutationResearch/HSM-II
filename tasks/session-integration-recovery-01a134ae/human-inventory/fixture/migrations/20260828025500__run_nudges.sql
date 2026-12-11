-- Durable governed guidance for runs: the nudge half of the steer/nudge split
-- (claudedocs/AGENT_STEER_GOVERNANCE_DESIGN.md, hsm-agent-steer-governance-utg0).
--
-- Steer is the operator's interrupt authority: immediate, non-durable, refused
-- when the run is not live. A nudge is the governed complement: it is written
-- here first, so guidance to a parked task survives and is delivered on the
-- next run over the task. Delivery is cooperative — the worker loop drains
-- pending rows at its steer seam — and both halves are receipted on the task
-- ledger (run_nudge_sent / run_nudge_delivered), because send and seen are
-- different facts.
CREATE TABLE IF NOT EXISTS run_nudges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    -- Attested at the sending seam, never model-supplied.
    sender TEXT NOT NULL,
    -- How the sender was authorized: a parent run nudging its own spawn
    -- subtree, or an attested system principal (e.g. the SCM observer).
    authority TEXT NOT NULL CHECK (authority IN ('parent_run', 'system')),
    source_run_id UUID,
    -- Redacted before insert; the store never holds an unredacted body.
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    delivered_at TIMESTAMPTZ,
    delivered_run_id UUID,
    CONSTRAINT run_nudges_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks(company_id, id) ON DELETE CASCADE,
    -- parent_run authority must name the run it claims; system must not.
    CONSTRAINT run_nudges_authority_shape_chk
        CHECK ((authority = 'parent_run') = (source_run_id IS NOT NULL)),
    -- Delivery is one fact: both columns or neither.
    CONSTRAINT run_nudges_delivery_shape_chk
        CHECK ((delivered_at IS NULL) = (delivered_run_id IS NULL))
);

CREATE INDEX IF NOT EXISTS run_nudges_pending_idx
    ON run_nudges (company_id, task_id, created_at)
    WHERE delivered_at IS NULL;
