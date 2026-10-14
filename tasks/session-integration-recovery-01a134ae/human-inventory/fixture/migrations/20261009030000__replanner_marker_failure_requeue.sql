-- Explicit admin-only repair for already-failed historical marker attempts.
-- Schema migration installs this seam; an administrator invokes it deliberately.
--
-- This seam requeues only recovery executions that were terminalized by the
-- historical missing `role: advisory` on the exact internal proposal marker.
-- It retains the failed event, failed receipt, last_error, and attempt count.

CREATE OR REPLACE FUNCTION public.validate_recovery_execution_outbox_terminal_receipt()
RETURNS trigger
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    expected_action TEXT;
    marker_requeue BOOLEAN;
BEGIN
    marker_requeue := TG_OP = 'UPDATE'
        AND OLD.status = 'failed'
        AND NEW.status = 'pending';

    IF TG_OP = 'INSERT' AND NEW.status <> 'pending' THEN
        RAISE EXCEPTION 'recovery outbox must be inserted pending'
            USING ERRCODE = 'check_violation';
    ELSIF TG_OP = 'UPDATE' AND NOT (
        (OLD.status = 'pending' AND NEW.status IN ('pending', 'executing'))
        OR (OLD.status = 'executing'
            AND NEW.status IN ('pending', 'executing', 'applied', 'failed'))
        OR (OLD.status IN ('applied', 'failed') AND NEW.status = OLD.status)
        OR marker_requeue
    ) THEN
        RAISE EXCEPTION 'invalid recovery outbox status transition % -> %',
            OLD.status, NEW.status USING ERRCODE = 'check_violation';
    END IF;

    IF marker_requeue AND NOT (
        pg_has_role(session_user, 'hsm_admin', 'MEMBER')
        AND current_setting('hsm.recovery_marker_requeue_id', true)
            IS NOT DISTINCT FROM NEW.id::TEXT
        AND OLD.id = NEW.id
        AND OLD.company_id = NEW.company_id
        AND OLD.proposal_task_id = NEW.proposal_task_id
        AND OLD.failed_task_id = NEW.failed_task_id
        AND OLD.action = NEW.action
        AND OLD.approval_event_seq = NEW.approval_event_seq
        AND OLD.attempt_count = NEW.attempt_count
        AND OLD.lease_generation IS NULL
        AND NEW.lease_generation IS NULL
        AND OLD.lease_expires_at IS NULL
        AND NEW.lease_expires_at IS NULL
        AND OLD.applied_at IS NULL
        AND NEW.applied_at IS NULL
        AND OLD.last_error IS NOT DISTINCT FROM
            'encountered unexpected or invalid data: recovery proposal terminal settlement refused: required_capability_unresolved'
        AND NEW.last_error IS NOT DISTINCT FROM OLD.last_error
        AND EXISTS (
            SELECT 1
              FROM public.governance_events receipt
             WHERE receipt.company_id = NEW.company_id
               AND receipt.actor = 'replanner'
               AND receipt.action = 'recovery_execution_retry_scheduled'
               AND receipt.subject_type = 'task'
               AND receipt.subject_id = NEW.proposal_task_id::TEXT
               AND receipt.origin = 'system'
               AND receipt.payload->>'schema' =
                   'company_os.recovery_marker_requeue.v1'
               AND receipt.payload->>'execution_id' = NEW.id::TEXT
               AND receipt.payload->>'proposal_task_id' =
                   NEW.proposal_task_id::TEXT
               AND receipt.payload->>'failed_task_id' = NEW.failed_task_id::TEXT
               AND receipt.payload->>'reason_code' =
                   'replanner_advisory_marker_repaired'
        )
    ) THEN
        RAISE EXCEPTION 'failed recovery requeue requires exact admin repair evidence'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    IF NEW.status NOT IN ('applied', 'failed') THEN
        RETURN NEW;
    END IF;
    expected_action := CASE NEW.status
        WHEN 'applied' THEN 'recovery_execution_applied'
        ELSE 'recovery_execution_failed'
    END;
    IF NOT EXISTS (
        SELECT 1
          FROM public.governance_events receipt
         WHERE receipt.company_id = NEW.company_id
           AND receipt.action = expected_action
           AND receipt.subject_type = 'task'
           AND receipt.subject_id = NEW.proposal_task_id::TEXT
           AND receipt.origin = 'system'
           AND COALESCE(
                 receipt.payload->'execution'->>'execution_id',
                 receipt.payload->>'execution_id'
               ) = NEW.id::TEXT
    ) THEN
        RAISE EXCEPTION 'terminal recovery outbox status requires its atomic system receipt'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_requeue_replanner_marker_failure(
    p_execution_id UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    execution_row public.company_recovery_execution_outbox%ROWTYPE;
    lookup_company_id UUID;
    lookup_proposal_task_id UUID;
    proposal_state TEXT;
    proposal_requires_human BOOLEAN;
    proposal_parent_task_id UUID;
    proposal_capability_refs JSONB;
    parent_state TEXT;
    failure_event_seq BIGINT;
    retry_event_seq BIGINT;
    previous_requeue_setting TEXT;
    changed BIGINT;
BEGIN
    IF NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'replanner marker failure requeue requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- Resolve identity without taking the outbox lock, then follow the same
    -- proposal/parent -> outbox lock order as the live replanner.
    SELECT execution.company_id, execution.proposal_task_id
      INTO lookup_company_id, lookup_proposal_task_id
      FROM public.company_recovery_execution_outbox execution
     WHERE execution.id = p_execution_id;
    IF NOT FOUND THEN
        RETURN FALSE;
    END IF;

    SELECT proposal.state, proposal.requires_human, proposal.parent_task_id,
           proposal.capability_refs, parent.state
      INTO proposal_state, proposal_requires_human, proposal_parent_task_id,
           proposal_capability_refs, parent_state
      FROM public.tasks proposal
      JOIN public.tasks parent
        ON parent.company_id = proposal.company_id
       AND parent.id = proposal.parent_task_id
     WHERE proposal.company_id = lookup_company_id
       AND proposal.id = lookup_proposal_task_id
     FOR UPDATE OF proposal, parent;
    IF NOT FOUND THEN
        RETURN FALSE;
    END IF;

    SELECT * INTO execution_row
      FROM public.company_recovery_execution_outbox execution
     WHERE execution.id = p_execution_id
       AND execution.company_id = lookup_company_id
       AND execution.proposal_task_id = lookup_proposal_task_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RETURN FALSE;
    END IF;

    IF proposal_state <> 'in_progress'
       OR proposal_requires_human
       OR proposal_parent_task_id IS DISTINCT FROM execution_row.failed_task_id
       OR parent_state IN ('done', 'closed', 'cancelled')
       OR proposal_capability_refs IS DISTINCT FROM
          '[{"kind":"replanner","ref":"replan_proposal","role":"advisory"}]'::JSONB
       OR execution_row.status <> 'failed'
       OR execution_row.attempt_count < 1
       OR execution_row.lease_generation IS NOT NULL
       OR execution_row.lease_expires_at IS NOT NULL
       OR execution_row.applied_at IS NOT NULL
       OR execution_row.last_error IS DISTINCT FROM
          'encountered unexpected or invalid data: recovery proposal terminal settlement refused: required_capability_unresolved'
       OR NOT EXISTS (
           SELECT 1
             FROM public.task_events approval
            WHERE approval.task_id = execution_row.proposal_task_id
              AND approval.company_id = execution_row.company_id
              AND approval.seq = execution_row.approval_event_seq
              AND approval.event_type = 'recovery_proposal_approved'
              AND approval.payload->>'schema' =
                  'company_os.recovery_proposal_event.v1'
              AND approval.payload->>'proposal_task_id' =
                  execution_row.proposal_task_id::TEXT
              AND approval.payload->>'failed_task_id' =
                  execution_row.failed_task_id::TEXT
              AND approval.payload->>'recovery' = execution_row.action
       ) THEN
        RAISE EXCEPTION 'recovery execution is not the exact repaired-marker failure'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT failure.seq INTO failure_event_seq
      FROM public.task_events failure
     WHERE failure.task_id = execution_row.proposal_task_id
       AND failure.company_id = execution_row.company_id
       AND failure.event_type = 'recovery_proposal_execution_failed'
       AND failure.payload->>'schema' =
           'company_os.recovery_proposal_event.v1'
       AND failure.payload->>'proposal_task_id' =
           execution_row.proposal_task_id::TEXT
       AND failure.payload->>'failed_task_id' = execution_row.failed_task_id::TEXT
       AND failure.payload->>'execution_id' = execution_row.id::TEXT
       AND failure.payload->>'terminal' = 'true'
       AND failure.payload->>'error' = execution_row.last_error
     ORDER BY failure.seq DESC
     LIMIT 1;
    IF failure_event_seq IS NULL OR NOT EXISTS (
        SELECT 1
          FROM public.governance_events receipt
         WHERE receipt.company_id = execution_row.company_id
           AND receipt.actor = 'replanner'
           AND receipt.action = 'recovery_execution_failed'
           AND receipt.subject_type = 'task'
           AND receipt.subject_id = execution_row.proposal_task_id::TEXT
           AND receipt.origin = 'system'
           AND receipt.payload->>'proposal_task_id' =
               execution_row.proposal_task_id::TEXT
           AND receipt.payload->>'failed_task_id' = execution_row.failed_task_id::TEXT
           AND receipt.payload->>'execution_id' = execution_row.id::TEXT
           AND receipt.payload->>'approval_event_seq' =
               execution_row.approval_event_seq::TEXT
           AND receipt.payload->>'terminal' = 'true'
    ) THEN
        RAISE EXCEPTION 'recovery execution lacks its exact retained failure evidence'
            USING ERRCODE = 'check_violation';
    END IF;

    UPDATE public.tasks task
       SET next_event_seq = task.next_event_seq + 1
     WHERE task.company_id = execution_row.company_id
       AND task.id = execution_row.proposal_task_id
     RETURNING task.next_event_seq INTO retry_event_seq;
    IF retry_event_seq IS NULL THEN
        RAISE EXCEPTION 'recovery proposal disappeared during marker repair'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.task_events(
        task_id, company_id, event_type, actor, payload, seq
    ) VALUES (
        execution_row.proposal_task_id,
        execution_row.company_id,
        'recovery_proposal_execution_retry_scheduled',
        'replanner',
        jsonb_build_object(
            'schema', 'company_os.recovery_proposal_event.v1',
            'proposal_task_id', execution_row.proposal_task_id,
            'failed_task_id', execution_row.failed_task_id,
            'execution_id', execution_row.id,
            'approval_event_seq', execution_row.approval_event_seq,
            'prior_failure_event_seq', failure_event_seq,
            'attempt_count', execution_row.attempt_count,
            'terminal', false,
            'reason_code', 'replanner_advisory_marker_repaired'
        ),
        retry_event_seq
    );

    INSERT INTO public.governance_events(
        company_id, actor, action, subject_type, subject_id, payload, origin
    ) VALUES (
        execution_row.company_id,
        'replanner',
        'recovery_execution_retry_scheduled',
        'task',
        execution_row.proposal_task_id::TEXT,
        jsonb_build_object(
            'schema', 'company_os.recovery_marker_requeue.v1',
            'proposal_task_id', execution_row.proposal_task_id,
            'failed_task_id', execution_row.failed_task_id,
            'execution_id', execution_row.id,
            'approval_event_seq', execution_row.approval_event_seq,
            'prior_failure_event_seq', failure_event_seq,
            'attempt_count', execution_row.attempt_count,
            'terminal', false,
            'reason_code', 'replanner_advisory_marker_repaired'
        ),
        'system'
    );

    previous_requeue_setting :=
        current_setting('hsm.recovery_marker_requeue_id', true);
    PERFORM set_config(
        'hsm.recovery_marker_requeue_id', execution_row.id::TEXT, true
    );
    UPDATE public.company_recovery_execution_outbox execution
       SET status = 'pending',
           next_attempt_at = clock_timestamp(),
           updated_at = clock_timestamp()
     WHERE execution.id = execution_row.id
       AND execution.status = 'failed';
    GET DIAGNOSTICS changed = ROW_COUNT;
    PERFORM set_config(
        'hsm.recovery_marker_requeue_id',
        COALESCE(previous_requeue_setting, ''),
        true
    );
    IF changed <> 1 THEN
        RAISE EXCEPTION 'recovery execution changed before marker repair requeue'
            USING ERRCODE = 'serialization_failure';
    END IF;
    RETURN TRUE;
END
$$;

REVOKE ALL ON FUNCTION public.company_requeue_replanner_marker_failure(UUID)
    FROM PUBLIC;

DO $grant_replanner_marker_requeue$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        RAISE EXCEPTION 'hsm_admin role is required for replanner marker repair';
    END IF;
    GRANT EXECUTE
        ON FUNCTION public.company_requeue_replanner_marker_failure(UUID)
        TO hsm_admin;
END
$grant_replanner_marker_requeue$;
