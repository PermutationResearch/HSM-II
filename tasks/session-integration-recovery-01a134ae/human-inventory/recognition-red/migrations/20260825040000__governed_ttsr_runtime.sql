-- Governed TTSR runtime ledger. Trainer binaries remain deployment-allowlisted;
-- this schema persists immutable invocation evidence, cleanup obligations, and
-- terminal outcomes so process loss cannot erase ownership.

CREATE TABLE public.company_ttsr_sessions (
    id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    workspace_slug TEXT NOT NULL,
    trainer_key TEXT NOT NULL,
    trainer_revision BIGINT NOT NULL,
    trainer_policy_digest TEXT NOT NULL,
    student_prompt_receipt_digest TEXT NOT NULL,
    teacher_prompt_receipt_digest TEXT NOT NULL,
    dataset_evidence_digest TEXT NOT NULL,
    invocation JSONB NOT NULL,
    request_digest TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    authenticated_actor TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    cleanup_state TEXT NOT NULL DEFAULT 'none',
    worker_id TEXT,
    claim_token_digest TEXT,
    claim_expires_at TIMESTAMPTZ,
    heartbeat_at TIMESTAMPTZ,
    cancel_requested_at TIMESTAMPTZ,
    workspace_isolation_receipt_digest TEXT,
    workspace_release_state TEXT NOT NULL DEFAULT 'pending',
    workspace_released_at TIMESTAMPTZ,
    outcome JSONB,
    destruction_receipt JSONB,
    terminal_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ,
    CONSTRAINT company_ttsr_sessions_company_id_id_uq UNIQUE(company_id,id),
    CONSTRAINT company_ttsr_sessions_run_fk FOREIGN KEY(company_id,run_id)
        REFERENCES public.agent_runs_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_ttsr_sessions_workspace_chk CHECK (
        workspace_slug ~ '^workspace-[0-9a-f]{32}$'
    ),
    CONSTRAINT company_ttsr_sessions_trainer_chk CHECK (
        trainer_key ~ '^[A-Za-z0-9._-]{1,128}$' AND trainer_revision>0
    ),
    CONSTRAINT company_ttsr_sessions_digest_chk CHECK (
        trainer_policy_digest ~ '^sha256:[0-9a-f]{64}$'
        AND student_prompt_receipt_digest ~ '^sha256:[0-9a-f]{64}$'
        AND teacher_prompt_receipt_digest ~ '^sha256:[0-9a-f]{64}$'
        AND student_prompt_receipt_digest<>teacher_prompt_receipt_digest
        AND dataset_evidence_digest ~ '^sha256:[0-9a-f]{64}$'
        AND request_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    CONSTRAINT company_ttsr_sessions_actor_chk CHECK (
        btrim(authenticated_actor)<>'' AND char_length(authenticated_actor)<=200
    ),
    CONSTRAINT company_ttsr_sessions_idempotency_key_chk CHECK (
        btrim(idempotency_key)=idempotency_key
        AND idempotency_key<>''
        AND char_length(idempotency_key)<=200
        AND idempotency_key !~ '[[:cntrl:]]'
    ),
    CONSTRAINT company_ttsr_sessions_claim_token_chk CHECK (
        claim_token_digest IS NULL OR claim_token_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_ttsr_sessions_status_chk CHECK (
        status IN ('queued','running','succeeded','failed','refused','abandoned','cancelled')
    ),
    CONSTRAINT company_ttsr_sessions_cleanup_chk CHECK (
        cleanup_state IN ('none','pending','confirmed')
    ),
    CONSTRAINT company_ttsr_sessions_invocation_chk CHECK (
        jsonb_typeof(invocation)='object'
        AND invocation->>'schema'='company_os.ttsr.invocation.v1'
    ),
    CONSTRAINT company_ttsr_sessions_workspace_receipt_chk CHECK (
        workspace_isolation_receipt_digest IS NULL
        OR workspace_isolation_receipt_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    CONSTRAINT company_ttsr_sessions_workspace_release_chk CHECK (
        (workspace_release_state='pending' AND workspace_released_at IS NULL)
        OR (workspace_release_state='confirmed' AND workspace_released_at IS NOT NULL)
    ),
    CONSTRAINT company_ttsr_sessions_lifecycle_chk CHECK (
        (status='queued' AND cleanup_state='none' AND started_at IS NULL AND finished_at IS NULL)
        OR (status='running' AND cleanup_state='pending' AND started_at IS NOT NULL AND finished_at IS NULL)
        OR (status='succeeded' AND cleanup_state='confirmed' AND outcome IS NOT NULL
            AND destruction_receipt IS NOT NULL AND finished_at IS NOT NULL)
        OR (status IN ('failed','abandoned') AND cleanup_state IN ('pending','confirmed')
            AND terminal_error IS NOT NULL AND finished_at IS NOT NULL)
        OR (status='cancelled' AND cleanup_state IN ('none','pending','confirmed')
            AND terminal_error IS NOT NULL AND finished_at IS NOT NULL)
        OR (status='refused' AND cleanup_state='none' AND terminal_error IS NOT NULL
            AND finished_at IS NOT NULL)
    )
);

CREATE UNIQUE INDEX company_ttsr_sessions_request_uq
    ON public.company_ttsr_sessions(company_id,request_digest);
CREATE UNIQUE INDEX company_ttsr_sessions_idempotency_key_uq
    ON public.company_ttsr_sessions(company_id,idempotency_key);
CREATE UNIQUE INDEX company_ttsr_sessions_workspace_owner_uq
    ON public.company_ttsr_sessions(company_id,workspace_slug)
    WHERE workspace_release_state='pending';
CREATE INDEX company_ttsr_sessions_queue_idx
    ON public.company_ttsr_sessions(status,created_at,id) WHERE status='queued';
CREATE INDEX company_ttsr_sessions_cleanup_idx
    ON public.company_ttsr_sessions(cleanup_state,claim_expires_at,created_at,id)
    WHERE cleanup_state='pending';
CREATE INDEX company_ttsr_sessions_workspace_release_idx
    ON public.company_ttsr_sessions(workspace_release_state,claim_expires_at,created_at,id)
    WHERE workspace_release_state='pending';

CREATE TABLE public.company_ttsr_session_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    session_id UUID NOT NULL,
    event_type TEXT NOT NULL,
    authenticated_actor TEXT NOT NULL,
    evidence JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_ttsr_session_events_session_fk FOREIGN KEY(company_id,session_id)
        REFERENCES public.company_ttsr_sessions(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_ttsr_session_events_type_chk CHECK (
        event_type IN ('queued','cleanup_armed','invocation_revalidated','heartbeat','succeeded','failed',
                       'refused','abandoned','cancellation_requested','cancelled','cleanup_recovered',
                       'workspace_release_claimed','workspace_released')
    ),
    CONSTRAINT company_ttsr_session_events_actor_chk CHECK (
        btrim(authenticated_actor)<>'' AND char_length(authenticated_actor)<=200
    ),
    CONSTRAINT company_ttsr_session_events_evidence_chk CHECK (
        jsonb_typeof(evidence)='object'
        AND evidence->>'schema'='company_os.ttsr.session_event.v1'
    )
);

CREATE INDEX company_ttsr_session_events_timeline_idx
    ON public.company_ttsr_session_events(company_id,session_id,created_at,id);

CREATE OR REPLACE FUNCTION public.company_ttsr_sessions_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path=pg_catalog,public
AS $$
BEGIN
    IF ROW(
        NEW.company_id,NEW.run_id,NEW.workspace_slug,NEW.trainer_key,NEW.trainer_revision,
        NEW.trainer_policy_digest,NEW.student_prompt_receipt_digest,
        NEW.teacher_prompt_receipt_digest,NEW.dataset_evidence_digest,
        NEW.invocation,NEW.request_digest,NEW.idempotency_key,
        NEW.authenticated_actor,NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id,OLD.run_id,OLD.workspace_slug,OLD.trainer_key,OLD.trainer_revision,
        OLD.trainer_policy_digest,OLD.student_prompt_receipt_digest,
        OLD.teacher_prompt_receipt_digest,OLD.dataset_evidence_digest,
        OLD.invocation,OLD.request_digest,OLD.idempotency_key,
        OLD.authenticated_actor,OLD.created_at
    ) THEN
        RAISE EXCEPTION 'TTSR invocation evidence is immutable' USING ERRCODE='55000';
    END IF;
    IF NOT (
        (OLD.status='queued' AND NEW.status IN ('queued','running','refused','cancelled'))
        OR (OLD.status='running' AND NEW.status IN ('running','succeeded','failed','abandoned','cancelled'))
        OR (OLD.status IN ('failed','abandoned','cancelled') AND NEW.status=OLD.status)
        OR (OLD.status IN ('succeeded','refused') AND NEW.status=OLD.status)
    ) THEN
        RAISE EXCEPTION 'invalid TTSR session lifecycle transition' USING ERRCODE='55000';
    END IF;
    IF NOT (
        NEW.cleanup_state=OLD.cleanup_state
        OR (OLD.cleanup_state='none' AND NEW.cleanup_state='pending')
        OR (OLD.cleanup_state='pending' AND NEW.cleanup_state='confirmed')
    ) THEN
        RAISE EXCEPTION 'invalid TTSR cleanup lifecycle transition' USING ERRCODE='55000';
    END IF;
    IF OLD.cancel_requested_at IS NOT NULL
       AND NEW.cancel_requested_at IS DISTINCT FROM OLD.cancel_requested_at THEN
        RAISE EXCEPTION 'TTSR cancellation request is immutable' USING ERRCODE='55000';
    END IF;
    IF OLD.workspace_isolation_receipt_digest IS NOT NULL
       AND NEW.workspace_isolation_receipt_digest
           IS DISTINCT FROM OLD.workspace_isolation_receipt_digest THEN
        RAISE EXCEPTION 'TTSR workspace receipt is immutable' USING ERRCODE='55000';
    END IF;
    IF OLD.workspace_release_state='confirmed'
       AND NEW.workspace_release_state IS DISTINCT FROM OLD.workspace_release_state THEN
        RAISE EXCEPTION 'TTSR workspace release confirmation is immutable'
            USING ERRCODE='55000';
    END IF;
    IF OLD.workspace_release_state='pending' AND NEW.workspace_release_state='confirmed'
       AND current_user<>'hsm_company_migration_owner' THEN
        RAISE EXCEPTION 'TTSR workspace release requires governed settlement'
            USING ERRCODE='42501';
    END IF;
    IF OLD.cleanup_state='pending' AND NEW.cleanup_state='confirmed'
       AND current_user<>'hsm_company_migration_owner' THEN
        RAISE EXCEPTION 'TTSR cleanup confirmation requires governed settlement'
            USING ERRCODE='42501';
    END IF;
    IF ROW(NEW.worker_id,NEW.claim_token_digest,NEW.claim_expires_at,NEW.heartbeat_at)
       IS DISTINCT FROM ROW(OLD.worker_id,OLD.claim_token_digest,OLD.claim_expires_at,OLD.heartbeat_at)
       AND current_user<>'hsm_company_migration_owner' THEN
        RAISE EXCEPTION 'TTSR claim state requires governed claim functions'
            USING ERRCODE='42501';
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_ttsr_sessions_insert_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path=pg_catalog,public
AS $$
BEGIN
    IF current_user<>'hsm_company_migration_owner'
       AND NOT (
           NEW.status='queued' AND NEW.cleanup_state='none'
           AND NEW.worker_id IS NULL AND NEW.claim_token_digest IS NULL
           AND NEW.claim_expires_at IS NULL AND NEW.heartbeat_at IS NULL
           AND NEW.cancel_requested_at IS NULL
           AND NEW.workspace_isolation_receipt_digest IS NULL
           AND NEW.workspace_release_state='pending' AND NEW.workspace_released_at IS NULL
           AND NEW.outcome IS NULL AND NEW.destruction_receipt IS NULL
           AND NEW.terminal_error IS NULL AND NEW.started_at IS NULL
           AND NEW.finished_at IS NULL
       ) THEN
        RAISE EXCEPTION 'TTSR sessions must enter through the queued admission state'
            USING ERRCODE='42501';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_ttsr_sessions_insert_guard
BEFORE INSERT ON public.company_ttsr_sessions
FOR EACH ROW EXECUTE FUNCTION public.company_ttsr_sessions_insert_guard();

CREATE TRIGGER company_ttsr_sessions_guard
BEFORE UPDATE ON public.company_ttsr_sessions
FOR EACH ROW EXECUTE FUNCTION public.company_ttsr_sessions_guard();

CREATE OR REPLACE FUNCTION public.company_ttsr_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
BEGIN
    IF TG_OP='DELETE'
       AND NOT EXISTS(SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_ttsr_session_events is append-only' USING ERRCODE='55000';
END;
$$;

CREATE TRIGGER company_ttsr_session_events_append_only
BEFORE UPDATE OR DELETE ON public.company_ttsr_session_events
FOR EACH ROW EXECUTE FUNCTION public.company_ttsr_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_ttsr_claim_token_digest(
    p_claim_token TEXT
) RETURNS TEXT
LANGUAGE sql
IMMUTABLE
STRICT
PARALLEL SAFE
SET search_path=pg_catalog,public
AS $$
    SELECT encode(sha256(convert_to(
        'company_os.ttsr.claim.v1:' || p_claim_token,'UTF8'
    )),'hex')
$$;

CREATE OR REPLACE FUNCTION public.company_claim_next_ttsr_execution(
    p_worker_id TEXT,
    p_lease_seconds INTEGER DEFAULT 60
) RETURNS TABLE(company_id UUID,session_id UUID,invocation JSONB,claim_token TEXT)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    issued_claim_token TEXT := replace(gen_random_uuid()::text,'-','') ||
                               replace(gen_random_uuid()::text,'-','');
BEGIN
    IF btrim(COALESCE(p_worker_id,''))='' OR char_length(btrim(p_worker_id))>200
       OR p_lease_seconds<15 OR p_lease_seconds>300 THEN
        RAISE EXCEPTION 'invalid TTSR worker claim' USING ERRCODE='23514';
    END IF;
    RETURN QUERY
    WITH candidate AS (
        SELECT session.id,session.company_id,session.workspace_slug
          FROM public.company_ttsr_sessions session
         WHERE session.status='queued'
         ORDER BY session.created_at,session.id
         FOR UPDATE SKIP LOCKED
         LIMIT 1
    ), locked AS (
        SELECT candidate.*,
               pg_advisory_xact_lock(hashtextextended(
                   'company-os:ttsr-workspace:' || candidate.company_id::text || ':' ||
                   candidate.workspace_slug,0))
          FROM candidate
    ), claimed AS (
        UPDATE public.company_ttsr_sessions session
           SET status='running',cleanup_state='pending',worker_id=btrim(p_worker_id),
               claim_token_digest=public.company_ttsr_claim_token_digest(issued_claim_token),
               started_at=clock_timestamp(),heartbeat_at=clock_timestamp(),
               claim_expires_at=clock_timestamp()+make_interval(secs=>p_lease_seconds)
          FROM locked
         WHERE session.id=locked.id
        RETURNING session.company_id,session.id,session.invocation
    ), event AS (
        INSERT INTO public.company_ttsr_session_events(
            company_id,session_id,event_type,authenticated_actor,evidence
        )
        SELECT claimed.company_id,claimed.id,'cleanup_armed',btrim(p_worker_id),
               jsonb_build_object(
                   'schema','company_os.ttsr.session_event.v1',
                   'cleanup_state','pending','worker_id',btrim(p_worker_id)
               )
          FROM claimed
        RETURNING 1
    )
    SELECT claimed.company_id,claimed.id,claimed.invocation,issued_claim_token FROM claimed;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_claim_next_ttsr_cleanup(
    p_worker_id TEXT,
    p_stale_seconds INTEGER DEFAULT 60,
    p_lease_seconds INTEGER DEFAULT 60
) RETURNS TABLE(company_id UUID,session_id UUID,invocation JSONB,claim_token TEXT)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    issued_claim_token TEXT := replace(gen_random_uuid()::text,'-','') ||
                               replace(gen_random_uuid()::text,'-','');
BEGIN
    IF btrim(COALESCE(p_worker_id,''))='' OR char_length(btrim(p_worker_id))>200
       OR p_stale_seconds<30 OR p_stale_seconds>3600
       OR p_lease_seconds<15 OR p_lease_seconds>300 THEN
        RAISE EXCEPTION 'invalid TTSR cleanup claim' USING ERRCODE='23514';
    END IF;
    RETURN QUERY
    WITH candidate AS (
        SELECT session.id
          FROM public.company_ttsr_sessions session
         WHERE session.cleanup_state='pending'
           AND (
               session.status IN ('failed','abandoned','cancelled')
               OR (session.status='running'
                   AND COALESCE(session.heartbeat_at,session.started_at)
                       < clock_timestamp()-make_interval(secs=>p_stale_seconds))
           )
           AND (session.claim_expires_at IS NULL OR session.claim_expires_at<clock_timestamp())
         ORDER BY session.created_at,session.id
         FOR UPDATE SKIP LOCKED
         LIMIT 1
    ), claimed AS (
        UPDATE public.company_ttsr_sessions session
           SET status=CASE
                   WHEN session.status='running' AND session.cancel_requested_at IS NOT NULL
                       THEN 'cancelled'
                   WHEN session.status='running' THEN 'abandoned'
                   ELSE session.status END,
               terminal_error=CASE WHEN session.status='running'
                   AND session.cancel_requested_at IS NOT NULL
                   THEN 'governed cancellation requested before worker recovery'
                   WHEN session.status='running'
                   THEN 'worker process lost before durable terminal settlement'
                   ELSE session.terminal_error END,
               finished_at=CASE WHEN session.status='running'
                   THEN clock_timestamp() ELSE session.finished_at END,
               worker_id=btrim(p_worker_id),heartbeat_at=clock_timestamp(),
               claim_token_digest=public.company_ttsr_claim_token_digest(issued_claim_token),
               claim_expires_at=clock_timestamp()+make_interval(secs=>p_lease_seconds)
          FROM candidate
         WHERE session.id=candidate.id
        RETURNING session.company_id,session.id,session.invocation,session.status
    ), event AS (
        INSERT INTO public.company_ttsr_session_events(
            company_id,session_id,event_type,authenticated_actor,evidence
        )
        SELECT claimed.company_id,claimed.id,
               CASE
                   WHEN claimed.status='abandoned' THEN 'abandoned'
                   WHEN claimed.status='cancelled' THEN 'cancelled'
                   ELSE 'failed'
               END,
               btrim(p_worker_id),
               jsonb_build_object(
                   'schema','company_os.ttsr.session_event.v1',
                   'cleanup_state','pending','recovery_claimed',true,
                   'worker_id',btrim(p_worker_id)
               )
          FROM claimed
        RETURNING 1
    )
    SELECT claimed.company_id,claimed.id,claimed.invocation,issued_claim_token FROM claimed;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_heartbeat_ttsr_claim(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_lane TEXT,
    p_lease_seconds INTEGER DEFAULT 60
) RETURNS TABLE(active BOOLEAN,cancel_requested BOOLEAN)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
BEGIN
    IF p_claim_token !~ '^[0-9a-f]{64}$'
       OR p_lane NOT IN ('execution','cleanup','release')
       OR p_lease_seconds<15 OR p_lease_seconds>300 THEN
        RAISE EXCEPTION 'invalid TTSR heartbeat claim' USING ERRCODE='23514';
    END IF;
    RETURN QUERY
    UPDATE public.company_ttsr_sessions session
       SET heartbeat_at=clock_timestamp(),
           claim_expires_at=clock_timestamp()+make_interval(secs=>p_lease_seconds)
     WHERE session.company_id=p_company_id AND session.id=p_session_id
       AND session.worker_id=btrim(p_worker_id)
       AND session.claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND session.claim_expires_at>clock_timestamp()
       AND (
           (p_lane='execution' AND session.status='running'
               AND session.cleanup_state='pending')
           OR (p_lane='cleanup' AND session.status IN ('failed','abandoned','cancelled')
               AND session.cleanup_state='pending')
           OR (p_lane='release'
               AND session.status IN ('succeeded','failed','refused','abandoned','cancelled')
               AND session.cleanup_state<>'pending'
               AND session.workspace_release_state='pending')
       )
    RETURNING true,session.cancel_requested_at IS NOT NULL;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_arm_ttsr_cleanup(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_run_id UUID,
    p_trainer_policy_digest TEXT,
    p_dataset_evidence_digest TEXT,
    p_student_prompt_receipt_digest TEXT,
    p_teacher_prompt_receipt_digest TEXT,
    p_workspace_isolation_receipt_digest TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    armed_count BIGINT;
BEGIN
    UPDATE public.company_ttsr_sessions
       SET workspace_isolation_receipt_digest=p_workspace_isolation_receipt_digest
     WHERE company_id=p_company_id AND id=p_session_id AND run_id=p_run_id
       AND status='running' AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND claim_expires_at>clock_timestamp()
       AND trainer_policy_digest=p_trainer_policy_digest
       AND dataset_evidence_digest=p_dataset_evidence_digest
       AND student_prompt_receipt_digest=p_student_prompt_receipt_digest
       AND teacher_prompt_receipt_digest=p_teacher_prompt_receipt_digest
       AND (workspace_isolation_receipt_digest IS NULL
            OR workspace_isolation_receipt_digest=p_workspace_isolation_receipt_digest);
    GET DIAGNOSTICS armed_count=ROW_COUNT;
    RETURN armed_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_fail_ttsr_execution(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_terminal_error TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    settled_count BIGINT;
BEGIN
    IF btrim(COALESCE(p_terminal_error,''))='' OR char_length(p_terminal_error)>1000 THEN
        RAISE EXCEPTION 'invalid TTSR terminal error' USING ERRCODE='23514';
    END IF;
    UPDATE public.company_ttsr_sessions
       SET status='failed',terminal_error=p_terminal_error,finished_at=clock_timestamp(),
           claim_token_digest=NULL,claim_expires_at=NULL,heartbeat_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_session_id AND status='running'
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND cancel_requested_at IS NULL AND claim_expires_at>clock_timestamp();
    GET DIAGNOSTICS settled_count=ROW_COUNT;
    RETURN settled_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_settle_ttsr_cancellation(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    settled_count BIGINT;
BEGIN
    UPDATE public.company_ttsr_sessions
       SET status='cancelled',terminal_error='governed cancellation requested',
           finished_at=clock_timestamp(),claim_token_digest=NULL,
           claim_expires_at=NULL,heartbeat_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_session_id AND status='running'
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND cancel_requested_at IS NOT NULL AND claim_expires_at>clock_timestamp();
    GET DIAGNOSTICS settled_count=ROW_COUNT;
    RETURN settled_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_request_ttsr_cancellation(
    p_company_id UUID,
    p_session_id UUID
) RETURNS TABLE(effect TEXT,resulting_status TEXT,cleanup_state TEXT,event_type TEXT)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    current_session RECORD;
BEGIN
    SELECT session.status,session.cleanup_state,
           session.cancel_requested_at IS NOT NULL AS already_requested
      INTO current_session
      FROM public.company_ttsr_sessions session
     WHERE session.company_id=p_company_id AND session.id=p_session_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    IF current_session.status='queued' THEN
        UPDATE public.company_ttsr_sessions
           SET status='cancelled',cancel_requested_at=clock_timestamp(),
               terminal_error='governed cancellation requested before execution',
               finished_at=clock_timestamp()
         WHERE company_id=p_company_id AND id=p_session_id AND status='queued';
        RETURN QUERY SELECT 'cancelled_before_execution','cancelled',
            current_session.cleanup_state,'cancelled';
    ELSIF current_session.status='running' AND NOT current_session.already_requested THEN
        UPDATE public.company_ttsr_sessions
           SET cancel_requested_at=clock_timestamp()
         WHERE company_id=p_company_id AND id=p_session_id AND status='running'
           AND cancel_requested_at IS NULL;
        RETURN QUERY SELECT 'cancellation_requested','running',
            current_session.cleanup_state,'cancellation_requested';
    ELSIF current_session.status='running' THEN
        RETURN QUERY SELECT 'cancellation_already_requested','running',
            current_session.cleanup_state,NULL::TEXT;
    ELSE
        RETURN QUERY SELECT 'already_terminal',current_session.status,
            current_session.cleanup_state,NULL::TEXT;
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_settle_ttsr_success(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_outcome JSONB,
    p_receipt JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    expected_workspace_receipt TEXT;
    settled_count BIGINT;
BEGIN
    SELECT workspace_isolation_receipt_digest INTO expected_workspace_receipt
      FROM public.company_ttsr_sessions
     WHERE company_id=p_company_id AND id=p_session_id AND status='running'
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND cancel_requested_at IS NULL
       AND claim_expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND OR expected_workspace_receipt IS NULL
       OR jsonb_typeof(p_outcome)<>'object' OR jsonb_typeof(p_receipt)<>'object'
       OR p_receipt->>'session_id'<>p_session_id::text
       OR p_receipt->>'workspace_isolation_receipt_digest'<>expected_workspace_receipt
       OR p_receipt->>'destroyed'<>'true'
       OR COALESCE(p_receipt->>'evidence_digest','')
            !~ '^sha256:[0-9a-f]{64}$'
       OR jsonb_typeof(p_receipt->'state_ref_digests')<>'array'
       OR EXISTS(
            SELECT 1 FROM jsonb_array_elements_text(p_receipt->'state_ref_digests') AS item(value)
             WHERE item.value !~ '^sha256:[0-9a-f]{64}$')
       OR p_outcome->'destruction' IS DISTINCT FROM p_receipt THEN
        RETURN FALSE;
    END IF;
    UPDATE public.company_ttsr_sessions
       SET status='succeeded',cleanup_state='confirmed',outcome=p_outcome,
           destruction_receipt=p_receipt,finished_at=clock_timestamp(),
           claim_token_digest=NULL,claim_expires_at=NULL,heartbeat_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_session_id AND status='running'
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND cancel_requested_at IS NULL;
    GET DIAGNOSTICS settled_count=ROW_COUNT;
    RETURN settled_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_settle_ttsr_cleanup(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_workspace_receipt TEXT,
    p_receipt JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    stored_workspace_receipt TEXT;
    settled_count BIGINT;
BEGIN
    SELECT workspace_isolation_receipt_digest INTO stored_workspace_receipt
      FROM public.company_ttsr_sessions
     WHERE company_id=p_company_id AND id=p_session_id
       AND status IN ('failed','abandoned','cancelled')
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND claim_expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND OR p_workspace_receipt !~ '^sha256:[0-9a-f]{64}$'
       OR (stored_workspace_receipt IS NOT NULL
           AND stored_workspace_receipt<>p_workspace_receipt)
       OR jsonb_typeof(p_receipt)<>'object'
       OR p_receipt->>'session_id'<>p_session_id::text
       OR p_receipt->>'workspace_isolation_receipt_digest'<>p_workspace_receipt
       OR p_receipt->>'destroyed'<>'true'
       OR COALESCE(p_receipt->>'evidence_digest','')
            !~ '^sha256:[0-9a-f]{64}$'
       OR jsonb_typeof(p_receipt->'state_ref_digests')<>'array'
       OR EXISTS(
            SELECT 1 FROM jsonb_array_elements_text(p_receipt->'state_ref_digests') AS item(value)
             WHERE item.value !~ '^sha256:[0-9a-f]{64}$') THEN
        RETURN FALSE;
    END IF;
    UPDATE public.company_ttsr_sessions
       SET cleanup_state='confirmed',destruction_receipt=p_receipt,
           workspace_isolation_receipt_digest=COALESCE(
               workspace_isolation_receipt_digest,p_workspace_receipt),
           claim_token_digest=NULL,claim_expires_at=NULL,heartbeat_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_session_id
       AND status IN ('failed','abandoned','cancelled')
       AND cleanup_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token);
    GET DIAGNOSTICS settled_count=ROW_COUNT;
    RETURN settled_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_claim_next_ttsr_workspace_release(
    p_worker_id TEXT,
    p_lease_seconds INTEGER DEFAULT 60
) RETURNS TABLE(company_id UUID,session_id UUID,invocation JSONB,claim_token TEXT)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    issued_claim_token TEXT := replace(gen_random_uuid()::text,'-','') ||
                               replace(gen_random_uuid()::text,'-','');
BEGIN
    IF btrim(COALESCE(p_worker_id,''))='' OR char_length(btrim(p_worker_id))>200
       OR p_lease_seconds<15 OR p_lease_seconds>300 THEN
        RAISE EXCEPTION 'invalid TTSR workspace release claim' USING ERRCODE='23514';
    END IF;
    RETURN QUERY
    WITH candidate AS (
        SELECT session.id
          FROM public.company_ttsr_sessions session
         WHERE session.workspace_release_state='pending'
           AND session.status IN ('succeeded','failed','refused','abandoned','cancelled')
           AND session.cleanup_state<>'pending'
           AND (session.claim_expires_at IS NULL
                OR session.claim_expires_at<clock_timestamp())
         ORDER BY session.created_at,session.id
         FOR UPDATE SKIP LOCKED
         LIMIT 1
    ), claimed AS (
        UPDATE public.company_ttsr_sessions session
           SET worker_id=btrim(p_worker_id),heartbeat_at=clock_timestamp(),
               claim_token_digest=public.company_ttsr_claim_token_digest(issued_claim_token),
               claim_expires_at=clock_timestamp()+make_interval(secs=>p_lease_seconds)
          FROM candidate
         WHERE session.id=candidate.id
        RETURNING session.company_id,session.id,session.invocation
    ), event AS (
        INSERT INTO public.company_ttsr_session_events(
            company_id,session_id,event_type,authenticated_actor,evidence
        )
        SELECT claimed.company_id,claimed.id,'workspace_release_claimed',btrim(p_worker_id),
               jsonb_build_object(
                   'schema','company_os.ttsr.session_event.v1',
                   'worker_id',btrim(p_worker_id)
               )
          FROM claimed
        RETURNING 1
    )
    SELECT claimed.company_id,claimed.id,claimed.invocation,issued_claim_token FROM claimed;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_settle_ttsr_workspace_release(
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
SET row_security=off
AS $$
DECLARE
    settled_count BIGINT;
BEGIN
    UPDATE public.company_ttsr_sessions
       SET workspace_release_state='confirmed',workspace_released_at=clock_timestamp(),
           claim_token_digest=NULL,claim_expires_at=NULL,heartbeat_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_session_id
       AND workspace_release_state='pending' AND worker_id=btrim(p_worker_id)
       AND claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND status IN ('succeeded','failed','refused','abandoned','cancelled')
       AND cleanup_state<>'pending'
       AND claim_expires_at>clock_timestamp()
       AND EXISTS(
           SELECT 1 FROM public.company_vcs_broker_workspace_clones workspace
            WHERE workspace.company_id=p_company_id
              AND workspace.clone_workspace_slug=company_ttsr_sessions.workspace_slug
              AND workspace.state IN ('torn_down','reconciliation_required'));
    GET DIAGNOSTICS settled_count=ROW_COUNT;
    RETURN settled_count=1;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_vcs_workspace_issue_ttsr_release_capability(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_session_id UUID,
    p_worker_id TEXT,
    p_claim_token TEXT,
    p_expires_at TIMESTAMPTZ
) RETURNS TEXT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    clone RECORD;
BEGIN
    IF p_capability_hash IS NULL OR p_capability_hash !~ '^[0-9a-f]{64}$'
       OR p_expires_at<=clock_timestamp() THEN
        RAISE EXCEPTION 'invalid TTSR workspace release capability';
    END IF;
    SELECT workspace.repository_id,workspace.repository_generation,workspace.task_id,
           workspace.run_id,workspace.agent_id,workspace.generation,workspace.backend,
           workspace.clone_workspace_slug,
           session.claim_expires_at AS ttsr_claim_expires_at
      INTO clone
      FROM public.company_ttsr_sessions session
      JOIN public.company_vcs_broker_workspace_clones workspace
        ON workspace.company_id=session.company_id
       AND workspace.clone_workspace_slug=session.workspace_slug
     WHERE session.company_id=p_company_id AND session.id=p_session_id
       AND session.workspace_release_state='pending'
       AND session.worker_id=btrim(p_worker_id)
       AND session.claim_token_digest=public.company_ttsr_claim_token_digest(p_claim_token)
       AND session.claim_expires_at>clock_timestamp()
       AND session.status IN ('succeeded','failed','refused','abandoned','cancelled')
       AND session.cleanup_state<>'pending'
       AND workspace.state IN ('created','reconciliation_required');
    IF NOT FOUND THEN
        RAISE EXCEPTION 'TTSR workspace release capability has no exact terminal binding';
    END IF;
    PERFORM public.company_vcs_workspace_admin_issue_capability(
        p_capability_hash,p_company_id,clone.repository_id,clone.repository_generation,
        clone.task_id,clone.run_id,clone.agent_id,clone.generation,clone.backend,
        clone.clone_workspace_slug,LEAST(p_expires_at,clone.ttsr_claim_expires_at)
    );
    RETURN p_capability_hash;
END;
$$;

ALTER FUNCTION public.company_vcs_workspace_issue_ttsr_release_capability(
    TEXT,UUID,UUID,TEXT,TEXT,TIMESTAMPTZ
) OWNER TO hsm_vcs_ledger_owner;
GRANT SELECT ON public.company_ttsr_sessions TO hsm_vcs_ledger_owner;

ALTER TABLE public.company_ttsr_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_ttsr_session_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_ttsr_sessions
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_ttsr_session_events
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_ttsr_sessions,public.company_ttsr_session_events FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_ttsr_sessions_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_ttsr_sessions_insert_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_ttsr_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_claim_next_ttsr_execution(TEXT,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_claim_next_ttsr_cleanup(TEXT,INTEGER,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_heartbeat_ttsr_claim(UUID,UUID,TEXT,TEXT,TEXT,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_arm_ttsr_cleanup(UUID,UUID,TEXT,TEXT,UUID,TEXT,TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_fail_ttsr_execution(UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_settle_ttsr_cancellation(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_request_ttsr_cancellation(UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_settle_ttsr_success(UUID,UUID,TEXT,TEXT,JSONB,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_settle_ttsr_cleanup(UUID,UUID,TEXT,TEXT,TEXT,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_claim_next_ttsr_workspace_release(TEXT,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_settle_ttsr_workspace_release(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_vcs_workspace_issue_ttsr_release_capability(
    TEXT,UUID,UUID,TEXT,TEXT,TIMESTAMPTZ
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT ON public.company_ttsr_sessions TO hsm_company_runtime;
        GRANT SELECT,INSERT ON public.company_ttsr_session_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_claim_next_ttsr_execution(TEXT,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_claim_next_ttsr_cleanup(TEXT,INTEGER,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_heartbeat_ttsr_claim(UUID,UUID,TEXT,TEXT,TEXT,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_arm_ttsr_cleanup(UUID,UUID,TEXT,TEXT,UUID,TEXT,TEXT,TEXT,TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_fail_ttsr_execution(UUID,UUID,TEXT,TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_cancellation(UUID,UUID,TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_request_ttsr_cancellation(UUID,UUID)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_success(UUID,UUID,TEXT,TEXT,JSONB,JSONB)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_cleanup(UUID,UUID,TEXT,TEXT,TEXT,JSONB)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_claim_next_ttsr_workspace_release(TEXT,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_workspace_release(UUID,UUID,TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_vcs_workspace_issue_ttsr_release_capability(
            TEXT,UUID,UUID,TEXT,TEXT,TIMESTAMPTZ
        ) TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_reconciliation') THEN
        GRANT SELECT ON public.company_ttsr_sessions TO hsm_company_reconciliation;
        GRANT SELECT,INSERT ON public.company_ttsr_session_events TO hsm_company_reconciliation;
        GRANT EXECUTE ON FUNCTION public.company_claim_next_ttsr_cleanup(TEXT,INTEGER,INTEGER)
            TO hsm_company_reconciliation;
        GRANT EXECUTE ON FUNCTION public.company_heartbeat_ttsr_claim(UUID,UUID,TEXT,TEXT,TEXT,INTEGER)
            TO hsm_company_reconciliation;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_cleanup(UUID,UUID,TEXT,TEXT,TEXT,JSONB)
            TO hsm_company_reconciliation;
        GRANT EXECUTE ON FUNCTION public.company_claim_next_ttsr_workspace_release(TEXT,INTEGER)
            TO hsm_company_reconciliation;
        GRANT EXECUTE ON FUNCTION public.company_settle_ttsr_workspace_release(UUID,UUID,TEXT,TEXT)
            TO hsm_company_reconciliation;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_ttsr_sessions,public.company_ttsr_session_events
            TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_ttsr_sessions IS
    'Durable governed TTSR invocation, cleanup obligation, and terminal outcome ledger.';
COMMENT ON TABLE public.company_ttsr_session_events IS
    'Append-only evidence for governed TTSR admission, execution, and recovery.';
