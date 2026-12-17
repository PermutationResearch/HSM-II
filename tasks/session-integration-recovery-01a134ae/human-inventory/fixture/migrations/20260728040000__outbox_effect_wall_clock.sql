-- Restore the outbox effect boundary lost when claim/close preparation moved
-- behind the runtime security-definer function.  A governance receipt insert
-- may wait on a concurrent lock long enough for the server-attested offer to
-- expire.  The inner block makes that receipt and the outbox operation one
-- rollback unit, while the sampled wall clock becomes the authoritative
-- creation/update time of the accepted effect.
CREATE OR REPLACE FUNCTION company_runtime_prepare_outbox(
    p_company_id UUID,p_bead_id TEXT,p_task_id UUID,p_run_id UUID,
    p_operation TEXT,p_idempotency_key TEXT,p_actor TEXT,
    p_governed_request_hash TEXT,p_not_after TIMESTAMPTZ
) RETURNS TABLE(operation_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_row RECORD; existing_operation RECORD; receipt_id UUID;
        v_operation_id UUID; computed_request_hash TEXT; receipt_payload JSONB;
        v_effect_at TIMESTAMPTZ;
        bounded_bead TEXT:=btrim(p_bead_id); bounded_actor TEXT:=btrim(p_actor);
        bounded_key TEXT:=btrim(p_idempotency_key);
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF bounded_bead!~'^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'
       OR bounded_actor='' OR char_length(bounded_actor)>200
       OR bounded_key='' OR char_length(bounded_key)>256
       OR p_operation NOT IN ('claim','close')
       OR (p_operation='claim' AND p_run_id IS NOT NULL)
       OR (p_operation='close' AND p_run_id IS NULL)
       OR (p_governed_request_hash IS NOT NULL
           AND p_governed_request_hash!~'^[0-9a-f]{64}$') THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid outbox preparation request';
    END IF;
    SELECT task.state,task.terminal_run_id,task.terminal_generation
      INTO STRICT task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    computed_request_hash:=encode(sha256(convert_to(
        'company_os.bead_outbox.request.v2'||chr(31)||bounded_bead||chr(31)||
        p_task_id::text||chr(31)||COALESCE(p_run_id::text,'')||chr(31)||
        p_operation||chr(31)||bounded_actor,'UTF8')),'hex');
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::text),
                                  hashtext('bead_outbox:'||bounded_key));
    SELECT operation.* INTO existing_operation
      FROM public.company_bead_outbox_operations operation
     WHERE operation.company_id=p_company_id
       AND operation.idempotency_key=bounded_key FOR UPDATE;
    IF FOUND THEN
        IF existing_operation.request_hash<>computed_request_hash THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='idempotency key is bound to a different Beads operation';
        END IF;
        RETURN QUERY SELECT existing_operation.id,FALSE;
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.bead_id=bounded_bead
           AND correlation.task_id=p_task_id AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='bead is not linked to task';
    END IF;
    IF p_operation='claim' AND task_row.state<>'open' THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='claim task is not open';
    ELSIF p_operation='close' THEN
        IF task_row.state<>'close_pending'
           OR task_row.terminal_run_id IS DISTINCT FROM p_run_id
           OR NOT EXISTS (
               SELECT 1 FROM public.bead_task_correlations completion
                WHERE completion.company_id=p_company_id
                  AND completion.bead_id=bounded_bead
                  AND completion.task_id=p_task_id
                  AND completion.run_id=p_run_id
                  AND completion.phase='completed'
                  AND completion.outcome='success'
                  AND completion.receipt_id IS NOT NULL
           ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='close lacks exact successful correlated run evidence';
        END IF;
    END IF;
    IF p_not_after IS NOT NULL AND clock_timestamp()>=p_not_after THEN
        RETURN;
    END IF;
    receipt_payload:=jsonb_build_object(
        'schema','company_os.bead_outbox.v2','operation',p_operation,
        'task_id',p_task_id,'run_id',p_run_id,'idempotency_key',bounded_key,
        'task_terminal_generation',CASE WHEN p_operation='close'
            THEN to_jsonb(task_row.terminal_generation) ELSE NULL END,
        'claim_preparation_request_hash',p_governed_request_hash
    );

    BEGIN
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,severity,origin
        ) VALUES (p_company_id,bounded_actor,'authored_bead_outbox_prepared','bead',
            bounded_bead,receipt_payload,'info','system') RETURNING id INTO receipt_id;

        -- The receipt insert above is the last operation that can block before
        -- the external effect is committed.  Sample once, reject expiry at
        -- that exact boundary, and reuse the sample for coherent timestamps.
        v_effect_at:=clock_timestamp();
        IF p_not_after IS NOT NULL AND v_effect_at>=p_not_after THEN
            RAISE EXCEPTION USING ERRCODE='P0H01',
                MESSAGE='outbox offer expired at effect boundary';
        END IF;

        INSERT INTO public.company_bead_outbox_operations(
            company_id,bead_id,task_id,run_id,operation,idempotency_key,
            request_hash,receipt_id,created_by,created_at,updated_at
        ) VALUES (p_company_id,bounded_bead,p_task_id,p_run_id,p_operation,bounded_key,
            computed_request_hash,receipt_id,bounded_actor,v_effect_at,v_effect_at)
        RETURNING id INTO v_operation_id;
        INSERT INTO public.company_bead_outbox_events(operation_id,sequence,kind,detail)
        VALUES (v_operation_id,0,'prepared',jsonb_build_object('receipt_id',receipt_id));
    EXCEPTION WHEN SQLSTATE 'P0H01' THEN
        IF v_effect_at IS NULL OR p_not_after IS NULL OR v_effect_at<p_not_after THEN
            RAISE;
        END IF;
        -- Rolling back this inner block removes the just-authored receipt;
        -- returning zero rows preserves the caller's typed expired result.
        RETURN;
    END;

    RETURN QUERY SELECT v_operation_id,TRUE;
END $$;
