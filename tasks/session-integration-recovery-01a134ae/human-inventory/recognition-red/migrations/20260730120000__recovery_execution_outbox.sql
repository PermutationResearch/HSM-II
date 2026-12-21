-- Approved recovery execution is a durable, fenced unit of work. Human
-- approval and enqueue commit together; the replanner may reclaim an expired
-- execution lease without replaying an already-applied graph mutation.

CREATE TABLE company_recovery_execution_outbox (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proposal_task_id    UUID NOT NULL,
    failed_task_id      UUID NOT NULL,
    action              TEXT NOT NULL,
    approval_event_seq  BIGINT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'pending',
    attempt_count       INTEGER NOT NULL DEFAULT 0,
    lease_generation    UUID,
    lease_expires_at    TIMESTAMPTZ,
    next_attempt_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error          TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    applied_at          TIMESTAMPTZ,

    CONSTRAINT recovery_outbox_proposal_fk
        FOREIGN KEY (company_id, proposal_task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT recovery_outbox_failed_task_fk
        FOREIGN KEY (company_id, failed_task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT recovery_outbox_approval_event_fk
        FOREIGN KEY (proposal_task_id, approval_event_seq)
        REFERENCES task_events(task_id, seq),
    CONSTRAINT recovery_outbox_action_chk
        CHECK (action IN ('retry', 'redecompose', 'cancel_downstream')),
    CONSTRAINT recovery_outbox_status_chk
        CHECK (status IN ('pending', 'executing', 'applied', 'failed')),
    CONSTRAINT recovery_outbox_attempt_chk CHECK (attempt_count >= 0),
    CONSTRAINT recovery_outbox_lease_chk CHECK (
        (status = 'executing' AND lease_generation IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR (status <> 'executing' AND lease_generation IS NULL AND lease_expires_at IS NULL)
    ),
    CONSTRAINT recovery_outbox_applied_chk CHECK (
        (status = 'applied' AND applied_at IS NOT NULL)
        OR (status <> 'applied' AND applied_at IS NULL)
    ),
    UNIQUE (company_id, proposal_task_id)
);

CREATE INDEX idx_recovery_execution_outbox_claim
    ON company_recovery_execution_outbox(status, next_attempt_at, lease_expires_at, created_at);

CREATE OR REPLACE FUNCTION validate_recovery_execution_outbox_identity()
RETURNS trigger
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.tasks proposal
          JOIN public.task_events approval
            ON approval.task_id = proposal.id
           AND approval.company_id = proposal.company_id
           AND approval.seq = NEW.approval_event_seq
         WHERE proposal.id = NEW.proposal_task_id
           AND proposal.company_id = NEW.company_id
           AND proposal.parent_task_id = NEW.failed_task_id
           AND proposal.capability_refs @>
               '[{"kind":"replanner","ref":"replan_proposal"}]'::JSONB
           AND approval.event_type = 'recovery_proposal_approved'
           AND approval.payload->>'failed_task_id' = NEW.failed_task_id::TEXT
           AND approval.payload->>'proposal_task_id' = NEW.proposal_task_id::TEXT
           AND approval.payload->>'recovery' = NEW.action
    ) THEN
        RAISE EXCEPTION 'recovery outbox identity does not match its approval event'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER recovery_execution_outbox_identity_trg
    BEFORE INSERT OR UPDATE ON company_recovery_execution_outbox
    FOR EACH ROW EXECUTE FUNCTION validate_recovery_execution_outbox_identity();

CREATE OR REPLACE FUNCTION validate_recovery_execution_outbox_terminal_receipt()
RETURNS trigger
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    expected_action TEXT;
BEGIN
    IF TG_OP='INSERT' AND NEW.status <> 'pending' THEN
        RAISE EXCEPTION 'recovery outbox must be inserted pending'
            USING ERRCODE = 'check_violation';
    ELSIF TG_OP='UPDATE' AND NOT (
        (OLD.status='pending' AND NEW.status IN ('pending','executing'))
        OR (OLD.status='executing' AND NEW.status IN ('pending','executing','applied','failed'))
        OR (OLD.status IN ('applied','failed') AND NEW.status=OLD.status)
    ) THEN
        RAISE EXCEPTION 'invalid recovery outbox status transition % -> %', OLD.status, NEW.status
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.status NOT IN ('applied','failed') THEN
        RETURN NEW;
    END IF;
    expected_action := CASE NEW.status
        WHEN 'applied' THEN 'recovery_execution_applied'
        ELSE 'recovery_execution_failed'
    END;
    IF NOT EXISTS (
        SELECT 1 FROM public.governance_events receipt
         WHERE receipt.company_id=NEW.company_id
           AND receipt.action=expected_action
           AND receipt.subject_type='task'
           AND receipt.subject_id=NEW.proposal_task_id::TEXT
           AND receipt.origin='system'
           AND COALESCE(
                 receipt.payload->'execution'->>'execution_id',
                 receipt.payload->>'execution_id'
               )=NEW.id::TEXT
    ) THEN
        RAISE EXCEPTION 'terminal recovery outbox status requires its atomic system receipt'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER recovery_execution_outbox_terminal_receipt_trg
    BEFORE INSERT OR UPDATE OF status ON company_recovery_execution_outbox
    FOR EACH ROW EXECUTE FUNCTION validate_recovery_execution_outbox_terminal_receipt();

-- Rolling-upgrade recovery: only exact, still-nonterminal approvals with an
-- immutable chosen action are safe to enqueue. Legacy inferred approvals stay
-- visible for human review rather than manufacturing authority.
INSERT INTO company_recovery_execution_outbox
    (company_id,proposal_task_id,failed_task_id,action,approval_event_seq)
SELECT proposal.company_id,proposal.id,proposal.parent_task_id,
       approval.payload->>'recovery',approval.seq
  FROM tasks proposal
  JOIN LATERAL (
      SELECT event.seq,event.payload
        FROM task_events event
       WHERE event.task_id=proposal.id
         AND event.company_id=proposal.company_id
         AND event.event_type='recovery_proposal_approved'
       ORDER BY event.seq DESC
       LIMIT 1
  ) approval ON true
 WHERE proposal.state='in_progress'
   AND proposal.requires_human=false
   AND proposal.parent_task_id IS NOT NULL
   AND proposal.capability_refs @>
       '[{"kind":"replanner","ref":"replan_proposal"}]'::JSONB
   AND approval.payload->>'recovery' IN ('retry','redecompose','cancel_downstream')
   AND approval.payload->>'failed_task_id'=proposal.parent_task_id::TEXT
   AND approval.payload->>'proposal_task_id'=proposal.id::TEXT
ON CONFLICT(company_id,proposal_task_id) DO NOTHING;

REVOKE ALL ON company_recovery_execution_outbox FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_recovery_execution_outbox TO hsm_company_runtime;
GRANT SELECT ON company_recovery_execution_outbox TO hsm_company_reconciler;
GRANT ALL ON company_recovery_execution_outbox TO hsm_admin;
