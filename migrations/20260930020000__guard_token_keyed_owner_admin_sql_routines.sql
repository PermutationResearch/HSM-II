-- Token, verifier, and bootstrap AG-3 authority guards.
--
-- `adapter_type IS NOT NULL` identifies a model-backed agent. Such agents may
-- keep an owner/admin label for routing or test coverage, but must not exercise
-- owner/admin authority. These routines identify principals by token, verifier
-- name, retained canary authority row, or first-run bootstrap target, so each
-- now rechecks current adapter state at the database boundary. The review
-- authority change trigger also revokes previously attested human authority
-- when an agent becomes model-backed. The write-side owner/admin invariant was
-- not used because the product and regression fixtures intentionally represent
-- model-backed agents whose stored role is owner/admin.
--
-- Definitions are based on the latest migration-chain bodies. CREATE OR REPLACE
-- preserves each routine's current owner and grants.

-- runtime first-credential recovery requires a human owner/admin.
CREATE OR REPLACE FUNCTION public.company_principal_token_issue(
    p_company_id UUID,
    p_principal TEXT,
    p_token_hash TEXT,
    p_expires_hours BIGINT,
    p_created_by TEXT,
    p_principal_kind TEXT,
    p_principal_id UUID
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER') THEN
        IF EXISTS (
            SELECT 1
              FROM public.company_principal_tokens AS token
             WHERE token.company_id = p_company_id
               AND token.status = 'active'
               AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
        ) THEN
            RAISE EXCEPTION 'runtime authority issuance requires an authenticated caller context'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
        IF p_principal_kind IS DISTINCT FROM 'company_agent'
           OR NOT EXISTS (
               SELECT 1 FROM public.company_agents AS owner
                WHERE owner.company_id = p_company_id
                  AND owner.id = p_principal_id
                  AND owner.name = p_principal
                  AND owner.name = p_created_by
                  AND owner.status = 'active'
                  AND lower(owner.role) IN ('owner', 'admin')
                  AND owner.adapter_type IS NULL
           ) THEN
            RAISE EXCEPTION 'runtime recovery may only self-issue the first owner credential'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    END IF;
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_principal_kind, p_principal_id, p_principal
    ) THEN
        RAISE EXCEPTION 'principal display does not match the active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, p_principal, p_token_hash, p_expires_hours,
        p_created_by, p_principal_kind, p_principal_id
    );
END
$$;

-- task tenant resolution requires a human owner/admin token.
CREATE OR REPLACE FUNCTION company_resolve_task_company_for_token(
    p_task_id UUID,p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE resolved_company_id UUID;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='runtime capability required to resolve task tenant';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash!~'^[0-9a-f]{64}$' THEN
        RETURN NULL;
    END IF;
    SELECT task.company_id INTO resolved_company_id
      FROM public.tasks task
      JOIN public.company_principal_tokens token
        ON token.company_id=task.company_id AND token.token_hash=p_token_hash
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE task.id=p_task_id
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND agent.status='active' AND agent.name=token.principal
       AND lower(agent.role) IN ('owner','admin')
       AND agent.adapter_type IS NULL;
    RETURN resolved_company_id;
END $$;

-- sealed flywheel admin tokens require a human owner/admin.
CREATE OR REPLACE FUNCTION public.company_flywheel_sealed_admin(
    p_company_id UUID,p_principal_token TEXT,p_at TIMESTAMPTZ
) RETURNS TABLE(token_id UUID,principal_id UUID,actor TEXT)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
SELECT token.id,token.principal_id,agent.name
  FROM public.company_principal_tokens token
  JOIN public.company_agents agent
    ON agent.company_id=token.company_id AND agent.id=token.principal_id
  JOIN public.company_flywheel_canary_admin_authorities authority
    ON authority.company_id=token.company_id
   AND authority.principal_token_id=token.id
   AND authority.principal_id=token.principal_id
 WHERE token.company_id=p_company_id
   AND token.token_hash=encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex')
   AND token.principal_kind='company_agent' AND token.status='active'
   AND (token.expires_at IS NULL OR token.expires_at>p_at)
   AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
   AND agent.adapter_type IS NULL
   AND authority.principal_name=agent.name
   AND authority.principal_role=lower(agent.role)
   AND authority.token_hash=token.token_hash
   AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at;
$$;

-- canary control authoring rechecks human owner/admin standing.
CREATE OR REPLACE FUNCTION public.company_apply_flywheel_canary_control(
    p_company_id UUID,
    p_principal_token TEXT,
    p_action TEXT,
    p_reason TEXT,
    p_max_score_gap BIGINT,
    p_blast_radius_bps SMALLINT,
    p_approval_expires_at TIMESTAMPTZ,
    p_review_artifact_id UUID,
    p_calibration_candidate_id UUID
) RETURNS public.company_flywheel_exploration_canary_controls
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    bound_company_id UUID;
    token_id UUID;
    authenticated_actor TEXT;
    latest public.company_flywheel_exploration_canary_controls%ROWTYPE;
    control_id UUID := gen_random_uuid();
    receipt_id UUID := gen_random_uuid();
    control_sequence BIGINT;
    control_created_at TIMESTAMPTZ := clock_timestamp();
    supersedes_id UUID;
    control public.company_flywheel_exploration_canary_controls%ROWTYPE;
    payload JSONB;
BEGIN
    bound_company_id := app_current_company_id();
    IF bound_company_id IS NULL OR bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NULLIF(btrim(p_principal_token),'') IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required';
    END IF;
    SELECT token.id,agent.name INTO token_id,authenticated_actor
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
      JOIN public.company_flywheel_canary_admin_authorities authority
        ON authority.company_id=token.company_id
       AND authority.principal_token_id=token.id
       AND authority.principal_id=token.principal_id
     WHERE token.company_id=p_company_id
       AND token.token_hash=encode(
           sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'
       )
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>control_created_at)
       AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
       AND agent.adapter_type IS NULL
       AND authority.principal_name=agent.name
       AND authority.principal_role=lower(agent.role)
       AND authority.token_hash=token.token_hash
       AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at
     FOR SHARE OF token,agent;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required';
    END IF;
    IF p_action NOT IN ('approve','revoke')
       OR btrim(COALESCE(p_reason,''))=''
       OR char_length(p_reason)>500 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid canary control action or reason';
    END IF;
    IF p_action='approve' THEN
        IF p_max_score_gap NOT BETWEEN 0 AND 100
           OR p_blast_radius_bps NOT BETWEEN 100 AND 500
           OR p_approval_expires_at<=control_created_at
           OR p_approval_expires_at>control_created_at+interval '7 days' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid bounded canary approval';
        END IF;
        IF NOT public.company_flywheel_canary_readiness_exists(
            p_company_id,p_review_artifact_id,p_calibration_candidate_id,authenticated_actor
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='canary approval requires an independent published review and eligible calibration candidate';
        END IF;
        supersedes_id := NULL;
    ELSE
        IF p_max_score_gap IS NOT NULL OR p_blast_radius_bps IS NOT NULL
           OR p_approval_expires_at IS NOT NULL
           OR p_review_artifact_id IS NOT NULL
           OR p_calibration_candidate_id IS NOT NULL THEN
            RAISE EXCEPTION USING ERRCODE='22023',
                MESSAGE='revocation cannot carry approval or readiness bounds';
        END IF;
        supersedes_id := latest.id;
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text)
    );
    SELECT * INTO latest
      FROM public.company_flywheel_exploration_canary_controls candidate
     WHERE candidate.company_id=p_company_id
       AND candidate.policy_version='hsm.flywheel.near-tie-canary.v1'
     ORDER BY candidate.ledger_sequence DESC LIMIT 1;
    IF p_action='approve' THEN
        IF FOUND AND latest.action='approve'
           AND latest.approval_expires_at>control_created_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='an unexpired canary approval is already active';
        END IF;
    ELSE
        IF NOT FOUND OR latest.action<>'approve'
           OR latest.approval_expires_at<=control_created_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='no active canary approval exists to revoke';
        END IF;
        supersedes_id := latest.id;
    END IF;

    control_sequence := nextval('public.company_flywheel_canary_control_seq'::regclass);
    payload := jsonb_build_object(
        'schema','hsm.flywheel.near-tie-canary-control.v1',
        'action',p_action,
        'policy_version','hsm.flywheel.near-tie-canary.v1',
        'supersedes_id',supersedes_id,
        'max_score_gap',p_max_score_gap,
        'blast_radius_bps',p_blast_radius_bps,
        'approval_expires_at',p_approval_expires_at,
        'review_artifact_id',p_review_artifact_id,
        'calibration_candidate_id',p_calibration_candidate_id,
        'reason',p_reason,
        'control_id',control_id,
        'control_created_at',control_created_at,
        'control_ledger_sequence',control_sequence,
        'governance',jsonb_build_object(
            'auth_mode','principal_token',
            'principal_token_id',token_id,
            'authenticated_principal',authenticated_actor,
            'scope','tasks:*'
        )
    );
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,
        severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,authenticated_actor,
        CASE p_action WHEN 'approve' THEN 'authored_flywheel_canary_approved'
                      ELSE 'authored_flywheel_canary_revoked' END,
        'flywheel_exploration_canary','hsm.flywheel.near-tie-canary.v1',payload,
        'warning','system',control_created_at
    );
    INSERT INTO public.company_flywheel_exploration_canary_controls(
        id,company_id,policy_version,action,supersedes_id,max_score_gap,
        blast_radius_bps,approval_expires_at,review_artifact_id,
        calibration_candidate_id,reason,actor,receipt_id,
        ledger_sequence,created_at
    ) VALUES(
        control_id,p_company_id,'hsm.flywheel.near-tie-canary.v1',p_action,
        supersedes_id,p_max_score_gap,p_blast_radius_bps,p_approval_expires_at,
        p_review_artifact_id,p_calibration_candidate_id,p_reason,authenticated_actor,
        receipt_id,control_sequence,control_created_at
    ) RETURNING * INTO control;
    UPDATE public.company_principal_tokens
       SET last_used_at=control_created_at
     WHERE company_id=p_company_id AND id=token_id;
    RETURN control;
END $$;

-- canary control receipts must name a human owner/admin.
CREATE OR REPLACE FUNCTION public.company_flywheel_canary_controls_validate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    target public.company_flywheel_exploration_canary_controls%ROWTYPE;
    receipt_actor TEXT;
    receipt_action TEXT;
    receipt_subject_type TEXT;
    receipt_subject_id TEXT;
    receipt_origin TEXT;
    receipt_payload JSONB;
    receipt_created_at TIMESTAMPTZ;
    receipt_token_id UUID;
    receipt_admin_count INTEGER;
    receipt_found BOOLEAN;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),
        hashtext(NEW.company_id::text)
    );
    IF NEW.action='revoke' THEN
        SELECT * INTO target
          FROM public.company_flywheel_exploration_canary_controls control
         WHERE control.company_id=NEW.company_id AND control.id=NEW.supersedes_id;
        IF NOT FOUND OR target.action<>'approve' OR target.policy_version<>NEW.policy_version THEN
            RAISE EXCEPTION 'canary revocation must target a same-company approval';
        END IF;
    END IF;
    SELECT event.actor,event.action,event.subject_type,event.subject_id,
           event.origin,event.payload,event.created_at
      INTO receipt_actor,receipt_action,receipt_subject_type,receipt_subject_id,
           receipt_origin,receipt_payload,receipt_created_at
      FROM public.governance_events event
     WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id;
    receipt_found := FOUND;
    receipt_token_id := (receipt_payload->'governance'->>'principal_token_id')::uuid;
    SELECT count(*)::integer INTO receipt_admin_count
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
      JOIN public.company_flywheel_canary_admin_authorities authority
        ON authority.company_id=token.company_id
       AND authority.principal_token_id=token.id
       AND authority.principal_id=token.principal_id
     WHERE token.company_id=NEW.company_id AND token.id=receipt_token_id
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>NEW.created_at)
       AND agent.status='active' AND agent.name=NEW.actor
       AND lower(agent.role) IN ('owner','admin')
       AND agent.adapter_type IS NULL
       AND authority.principal_name=agent.name
       AND authority.principal_role=lower(agent.role)
       AND authority.token_hash=token.token_hash
       AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at;
    IF NOT receipt_found
       OR receipt_actor IS DISTINCT FROM NEW.actor
       OR receipt_action IS DISTINCT FROM (CASE NEW.action
            WHEN 'approve' THEN 'authored_flywheel_canary_approved'
            ELSE 'authored_flywheel_canary_revoked'
          END)
       OR receipt_subject_type IS DISTINCT FROM 'flywheel_exploration_canary'
       OR receipt_subject_id IS DISTINCT FROM NEW.policy_version
       OR receipt_origin IS DISTINCT FROM 'system'
       OR receipt_payload->>'schema'
            IS DISTINCT FROM 'hsm.flywheel.near-tie-canary-control.v1'
       OR receipt_payload->>'action' IS DISTINCT FROM NEW.action
       OR receipt_payload->>'policy_version' IS DISTINCT FROM NEW.policy_version
       OR receipt_payload->>'supersedes_id' IS DISTINCT FROM NEW.supersedes_id::text
       OR receipt_payload->>'max_score_gap' IS DISTINCT FROM NEW.max_score_gap::text
       OR receipt_payload->>'blast_radius_bps' IS DISTINCT FROM NEW.blast_radius_bps::text
       OR (receipt_payload->>'approval_expires_at')::timestamptz
            IS DISTINCT FROM NEW.approval_expires_at
       OR receipt_payload->>'reason' IS DISTINCT FROM NEW.reason THEN
        RAISE EXCEPTION 'canary control receipt does not exactly bind the control row';
    END IF;
    IF receipt_payload->>'control_id' IS DISTINCT FROM NEW.id::text
       OR (receipt_payload->>'control_created_at')::timestamptz
            IS DISTINCT FROM NEW.created_at
       OR (receipt_payload->>'control_ledger_sequence')::bigint
            IS DISTINCT FROM NEW.ledger_sequence
       OR receipt_created_at IS DISTINCT FROM NEW.created_at
       OR receipt_payload->'governance'->>'auth_mode' IS DISTINCT FROM 'principal_token'
       OR receipt_payload->'governance'->>'authenticated_principal'
            IS DISTINCT FROM NEW.actor
       OR receipt_admin_count<>1 THEN
        RAISE EXCEPTION 'canary control receipt lacks exact authenticated admin provenance';
    END IF;
    RETURN NEW;
END $$;

-- reconciler break-glass token requires a human owner/admin.
CREATE OR REPLACE FUNCTION company_reconciler_break_glass(
    p_company_id UUID,p_task_id UUID,p_to_state TEXT,p_expected_run_id UUID,
    p_actor TEXT,p_principal_token_hash TEXT,p_reason TEXT,p_idempotency_key TEXT
) RETURNS TABLE(evidence_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_row RECORD; existing RECORD; receipt_id UUID; v_evidence_id UUID;
        v_principal_token_id UUID;
        computed_request_hash TEXT; residual JSONB;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NOT (
        (pg_has_role(session_user,'hsm_company_reconciler','MEMBER')
         AND NOT pg_has_role(session_user,'hsm_company_executor','MEMBER')
         AND NOT pg_has_role(session_user,'hsm_company_runtime','MEMBER'))
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='reconciler or migration-admin capability required';
    END IF;
    IF p_to_state NOT IN ('done','closed')
       OR btrim(p_actor)='' OR char_length(p_actor)>200
       OR p_principal_token_hash!~'^[0-9a-f]{64}$'
       OR btrim(p_reason)='' OR char_length(p_reason)>500
       OR btrim(p_idempotency_key)='' OR char_length(p_idempotency_key)>256 THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_invalid_request';
    END IF;

    -- Preserve the system-wide task -> evidence lock order. The route already
    -- authenticated before entering this privileged lane; this transaction
    -- still revalidates the exact token after it owns the task lock.
    SELECT task.state,task.terminal_run_id,task.terminal_generation
      INTO task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='task_not_found';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::text),
        hashtext('terminal_break_glass:'||btrim(p_idempotency_key))
    );
    SELECT token.id INTO v_principal_token_id
      FROM public.company_principal_tokens token
        JOIN public.company_agents agent ON agent.company_id=token.company_id
          AND agent.id=token.principal_id
        WHERE token.company_id=p_company_id AND token.token_hash=p_principal_token_hash
          AND token.principal=btrim(p_actor) AND token.principal_kind='company_agent'
          AND token.status='active' AND (token.expires_at IS NULL OR token.expires_at>now())
          AND agent.name=btrim(p_actor) AND agent.status='active'
          AND lower(agent.role) IN ('owner','admin')
          AND agent.adapter_type IS NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_owner_admin_required';
    END IF;

    computed_request_hash:=encode(sha256(convert_to(jsonb_build_object(
        'schema','company_os.linked_terminal_break_glass.v1','company_id',p_company_id,
        'task_id',p_task_id,'to_state',p_to_state,'expected_run_id',p_expected_run_id,
        'terminal_generation',task_row.terminal_generation,'actor',btrim(p_actor),
        'reason',btrim(p_reason))::text,'UTF8')),'hex');
    SELECT evidence.* INTO existing
      FROM public.company_task_terminal_break_glass evidence
     WHERE evidence.company_id=p_company_id
       AND evidence.idempotency_key=btrim(p_idempotency_key);
    IF FOUND THEN
        IF existing.request_hash<>computed_request_hash
           OR existing.task_id<>p_task_id OR existing.to_state<>p_to_state
           OR existing.expected_run_id IS DISTINCT FROM p_expected_run_id
           OR existing.actor<>btrim(p_actor) OR existing.reason<>btrim(p_reason) THEN
            RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_idempotency_mismatch';
        END IF;
        IF task_row.state<>existing.to_state
           OR task_row.terminal_generation<>existing.terminal_generation
           OR task_row.terminal_run_id IS DISTINCT FROM existing.expected_run_id
           OR NOT EXISTS (
               SELECT 1 FROM public.governance_events receipt
                WHERE receipt.company_id=p_company_id AND receipt.id=existing.receipt_id
                  AND receipt.action='authored_linked_terminal_break_glass'
                  AND receipt.origin='system' AND receipt.actor=existing.actor
                  AND receipt.subject_type='task' AND receipt.subject_id=p_task_id::text
                  AND receipt.payload->>'request_hash'=existing.request_hash
           ) THEN
            RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_stale_replay';
        END IF;
        RETURN QUERY SELECT existing.id,FALSE;
        RETURN;
    END IF;

    IF task_row.state IN ('done','closed') THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='task_already_terminal';
    ELSIF task_row.state<>'close_pending' THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_close_pending_required';
    ELSIF task_row.terminal_run_id IS DISTINCT FROM p_expected_run_id THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_wrong_terminal_run';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.task_id=p_task_id AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_unlinked_task';
    END IF;
    SELECT jsonb_agg(jsonb_build_object(
        'bead_id',CASE
            WHEN evidence.bead_id!~'^[A-Za-z0-9][A-Za-z0-9.-]{0,127}$'
              OR evidence.bead_id~*'(hsmp_|sk_(live|test|prod)_|bearer[[:space:]])'
            THEN '[redacted]' ELSE evidence.bead_id END,
        'violation',evidence.violation,
        'close_operation_id',evidence.close_operation_id,
        'close_run_id',evidence.close_run_id,'ledger_sequence',evidence.ledger_sequence
    ) ORDER BY evidence.bead_id) INTO residual
      FROM public.company_task_terminal_settlement_evidence(
          p_company_id,p_task_id,p_expected_run_id
      ) evidence WHERE evidence.violation IS NOT NULL;
    IF residual IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_settlement_already_satisfied';
    ELSIF jsonb_array_length(residual)>128 THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_link_bound_exceeded';
    END IF;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (p_company_id,btrim(p_actor),'authored_linked_terminal_break_glass',
        'task',p_task_id::text,jsonb_build_object(
          'schema','company_os.linked_terminal_break_glass.v1',
          'task_id',p_task_id,'from_state',task_row.state,'to_state',p_to_state,
          'expected_run_id',p_expected_run_id,'terminal_generation',task_row.terminal_generation,
          'reason',btrim(p_reason),'request_hash',computed_request_hash,
          'residual_inconsistency',residual,'auth_mode','principal_token',
          'principal_token_id',v_principal_token_id,
          'authenticated_principal',btrim(p_actor)),'warn','system')
    RETURNING id INTO receipt_id;
    INSERT INTO public.company_task_terminal_break_glass(
        company_id,task_id,from_state,to_state,expected_run_id,terminal_generation,
        reason,actor,idempotency_key,request_hash,residual_inconsistency,receipt_id
    ) VALUES (p_company_id,p_task_id,task_row.state,p_to_state,p_expected_run_id,
        task_row.terminal_generation,btrim(p_reason),btrim(p_actor),btrim(p_idempotency_key),
        computed_request_hash,residual,receipt_id) RETURNING id INTO v_evidence_id;
    UPDATE public.tasks SET state=p_to_state,updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_task_id AND state='close_pending';
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='40001',MESSAGE='break_glass_stale_replay';
    END IF;
    RETURN QUERY SELECT v_evidence_id,TRUE;
END $$;

-- observed cycle verifier must be a human owner/admin.
CREATE OR REPLACE FUNCTION public.company_finalize_observed_si_cycle(
    p_company_id UUID,
    p_source_run_id UUID,
    p_source_trace_id UUID,
    p_failure_event_id UUID,
    p_proposal_id UUID,
    p_eval_run_id UUID,
    p_ratchet_id UUID,
    p_promotion_id UUID,
    p_exposure_run_id UUID,
    p_exposure_trace_id UUID,
    p_outcome_apply_id UUID
) RETURNS UUID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    source_run RECORD;
    source_trace RECORD;
    failure RECORD;
    proposal RECORD;
    eval RECORD;
    pack_company UUID;
    pack_frozen_at TIMESTAMPTZ;
    target_count BIGINT;
    source_is_target BOOLEAN;
    target_without_steps BIGINT;
    ratchet RECORD;
    current_bound NUMERIC;
    apply_row RECORD;
    promotion RECORD;
    skill RECORD;
    exposure_run RECORD;
    exposure_trace RECORD;
    exposure_receipt UUID;
    proposal_receipt UUID;
    eval_receipt UUID;
    ratchet_receipt UUID;
    promotion_receipt UUID;
    outcome_receipt UUID;
    cycle_id UUID := gen_random_uuid();
    final_receipt UUID := gen_random_uuid();
    evidence JSONB;
    evidence_digest TEXT;
    existing_cycle RECORD;
    post_rate DOUBLE PRECISION;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE = '42501', MESSAGE = 'observed cycle tenant context mismatch';
    END IF;

    -- Serialize retries and concurrent finalizers for the same logical cycle.
    -- The unique index is the last line of defense; the advisory lock makes a
    -- retry return the already-published immutable artifact instead of racing
    -- its final receipt insert.
    PERFORM pg_advisory_xact_lock(
        20260813,
        hashtext(format('%s:%s:%s:%s:%s', p_company_id, p_source_run_id,
                        p_source_trace_id, p_proposal_id, p_promotion_id))
    );
    SELECT c.*
      INTO existing_cycle
      FROM public.company_observed_si_cycles c
     WHERE c.company_id = p_company_id
       AND c.source_run_id = p_source_run_id
       AND c.source_trace_id = p_source_trace_id
       AND c.proposal_id = p_proposal_id
       AND c.promotion_id = p_promotion_id;
    IF existing_cycle.id IS NOT NULL THEN
        IF existing_cycle.failure_event_id IS DISTINCT FROM p_failure_event_id
           OR existing_cycle.eval_run_id IS DISTINCT FROM p_eval_run_id
           OR existing_cycle.ratchet_id IS DISTINCT FROM p_ratchet_id
           OR existing_cycle.exposure_run_id IS DISTINCT FROM p_exposure_run_id
           OR existing_cycle.exposure_trace_id IS DISTINCT FROM p_exposure_trace_id
           OR existing_cycle.outcome_apply_id IS DISTINCT FROM p_outcome_apply_id THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='observed cycle retry supplied artifact ids that conflict with immutable evidence';
        END IF;
        RETURN existing_cycle.id;
    END IF;

    SELECT r.id, r.task_id, r.status, r.finished_at
      INTO source_run
      FROM public.agent_runs_stored r
     WHERE r.company_id = p_company_id AND r.id = p_source_run_id
     FOR SHARE;
    IF source_run.id IS NULL OR source_run.finished_at IS NULL
       OR source_run.status NOT IN ('error','timeout','cancelled') THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle source run is not a terminal failure';
    END IF;

    SELECT t.id, t.run_id, t.task_id, t.actor, t.outcome, t.failure_class,
           t.created_at, (SELECT count(*) FROM public.agent_run_trace_steps s WHERE s.trace_id=t.id) AS step_count
      INTO source_trace
      FROM public.agent_run_traces t
     WHERE t.company_id = p_company_id AND t.id = p_source_trace_id
     FOR SHARE;
    IF source_trace.id IS NULL OR source_trace.run_id IS DISTINCT FROM p_source_run_id
       OR source_trace.outcome NOT IN ('error','timeout','cancelled')
       OR btrim(COALESCE(source_trace.failure_class,'')) = ''
       OR source_trace.step_count = 0 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle source trace is missing exact non-empty failure evidence';
    END IF;

    SELECT f.id, f.run_id, f.failure_class
      INTO failure
      FROM public.run_failure_events f
     WHERE f.company_id = p_company_id AND f.id = p_failure_event_id
     FOR SHARE;
    IF failure.id IS NULL OR failure.run_id IS DISTINCT FROM p_source_run_id
       OR failure.failure_class IS DISTINCT FROM source_trace.failure_class THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle failure is not bound to the source run and trace';
    END IF;

    SELECT p.id, p.company_id, p.failure_event_id, p.trace_id, p.status,
           p.replay_passed, p.target_surface, p.patch_kind
      INTO proposal
      FROM public.self_improvement_proposals p
     WHERE p.company_id = p_company_id AND p.id = p_proposal_id
     FOR SHARE;
    IF proposal.id IS NULL OR proposal.failure_event_id IS DISTINCT FROM p_failure_event_id
       OR proposal.trace_id IS DISTINCT FROM p_source_trace_id
       OR proposal.status <> 'applied' THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle proposal is not trace-linked and applied';
    END IF;

    SELECT e.id, e.pack_id, e.stage, e.passed, e.result
      INTO eval
      FROM public.si_eval_runs e
     WHERE e.company_id = p_company_id AND e.id = p_eval_run_id
       AND e.proposal_id = p_proposal_id
     FOR SHARE;
    IF eval.id IS NULL OR eval.stage <> 'trace_replay' OR eval.passed IS NOT TRUE
       OR (eval.result->>'passed')::BOOLEAN IS DISTINCT FROM TRUE
       OR eval.pack_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle requires a passed configured trace replay eval';
    END IF;

    SELECT p.company_id, p.frozen_at
      INTO pack_company, pack_frozen_at
      FROM public.si_benchmark_packs p
     WHERE p.id = eval.pack_id;
    IF pack_company IS DISTINCT FROM p_company_id OR pack_frozen_at IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle eval pack is not frozen and tenant-bound';
    END IF;
    SELECT count(*) INTO target_count
      FROM public.si_benchmark_traces bt
      JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
     WHERE bt.pack_id = eval.pack_id
       AND pack.company_id = p_company_id
       AND bt.role = 'target';
    SELECT EXISTS(
        SELECT 1 FROM public.si_benchmark_traces bt
        JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
         WHERE bt.pack_id = eval.pack_id AND bt.role = 'target'
           AND pack.company_id = p_company_id
           AND bt.trace_id = p_source_trace_id
    ) INTO source_is_target;
    SELECT count(*) INTO target_without_steps
      FROM public.si_benchmark_traces bt
      JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
      LEFT JOIN public.agent_run_traces t ON t.id = bt.trace_id
     WHERE bt.pack_id = eval.pack_id AND bt.role = 'target'
       AND pack.company_id = p_company_id
       AND (t.company_id IS DISTINCT FROM p_company_id
            OR NOT EXISTS (SELECT 1 FROM public.agent_run_trace_steps s WHERE s.trace_id=bt.trace_id));
    IF target_count = 0 OR NOT source_is_target OR target_without_steps <> 0 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle eval lacks configured non-empty target traces';
    END IF;

    SELECT q.id, q.metric, q.metric_key, q.dataset_content_hash,
           q.bound_value, q.direction, q.higher_is_better
      INTO ratchet
      FROM public.company_quality_ratchet q
     WHERE q.company_id = p_company_id AND q.id = p_ratchet_id
     FOR SHARE;
    current_bound := public.company_quality_bound(
        p_company_id, 'failure_class_7d', source_trace.failure_class,
        repeat('0',64));
    IF ratchet.id IS NULL OR ratchet.metric <> 'failure_class_7d'
       OR ratchet.metric_key IS DISTINCT FROM source_trace.failure_class
       OR ratchet.dataset_content_hash <> repeat('0',64)
       OR ratchet.direction NOT IN ('establish','raise')
       OR current_bound IS NULL OR ratchet.bound_value IS DISTINCT FROM current_bound THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle quality ratchet is not the current absolute bound';
    END IF;

    SELECT a.id, a.proposal_id, a.outcome, a.effectiveness_score,
           a.effectiveness_checked_at, a.effectiveness_matured_at,
           a.rollback_eligible, a.evidence, a.created_at
      INTO apply_row
      FROM public.self_improvement_applies a
     WHERE a.company_id = p_company_id AND a.id = p_outcome_apply_id
       AND a.proposal_id = p_proposal_id
     FOR SHARE;
    post_rate := NULLIF(apply_row.evidence #>> '{measurement,post_rate_7d}','')::DOUBLE PRECISION;
    IF apply_row.id IS NULL OR apply_row.outcome <> 'applied'
       OR apply_row.effectiveness_score IS NULL
       OR apply_row.effectiveness_checked_at IS NULL
       OR apply_row.effectiveness_matured_at IS NULL
       OR apply_row.effectiveness_matured_at < apply_row.effectiveness_checked_at
       OR apply_row.rollback_eligible IS NOT TRUE
       OR post_rate IS NULL OR post_rate > current_bound THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle effectiveness is not mature, absolute, and rollback-eligible';
    END IF;

    SELECT tsp.id, tsp.trace_id, tsp.status, tsp.verifier, tsp.proposed_by,
           tsp.promoted_skill_id, tsp.verified_at, tsp.self_improvement_proposal_id
      INTO promotion
      FROM public.trace_skill_promotions tsp
     WHERE tsp.company_id = p_company_id AND tsp.id = p_promotion_id
     FOR SHARE;
    IF promotion.id IS NULL OR promotion.trace_id IS DISTINCT FROM p_source_trace_id
       OR promotion.status <> 'promoted'
       OR promotion.verifier IS NULL
       OR promotion.self_improvement_proposal_id IS DISTINCT FROM p_proposal_id
       OR promotion.promoted_skill_id IS NULL
       OR promotion.verified_at IS NULL
       OR lower(btrim(promotion.verifier)) = lower(btrim(source_trace.actor))
       OR lower(btrim(promotion.verifier)) = lower(btrim(promotion.proposed_by))
       OR NOT EXISTS (
           SELECT 1 FROM public.company_agents a
            WHERE a.company_id=p_company_id AND a.name=promotion.verifier
              AND a.status='active' AND lower(a.role) IN ('owner','admin')
              AND a.adapter_type IS NULL
       ) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle promotion lacks a separate authorized verifier';
    END IF;

    SELECT s.id, s.slug, s.contract_version, s.version, s.owner_ref,
           s.metadata, s.permissions, s.required_tools, s.expected_artifacts,
           s.eval_fixtures, s.governance_class, s.lifecycle,
           s.promotion_evidence, s.content_sha256, s.body
      INTO skill
      FROM public.company_skills s
     WHERE s.company_id = p_company_id AND s.id = promotion.promoted_skill_id
     FOR SHARE;
    IF skill.id IS NULL OR skill.contract_version <> 'hsm.company_skill.v1'
       OR btrim(COALESCE(skill.owner_ref,'')) = ''
       OR skill.lifecycle <> 'promoted'
       OR btrim(COALESCE(skill.version,'')) = '' OR skill.version = '0.0.0-imported'
       OR jsonb_typeof(skill.metadata) <> 'object'
       OR jsonb_typeof(skill.permissions) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.permissions) = 'array'
                                  THEN skill.permissions ELSE '[]'::jsonb END) = 0
       OR cardinality(skill.required_tools) = 0
       OR jsonb_typeof(skill.expected_artifacts) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.expected_artifacts) = 'array'
                                  THEN skill.expected_artifacts ELSE '[]'::jsonb END) = 0
       OR jsonb_typeof(skill.eval_fixtures) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.eval_fixtures) = 'array'
                                  THEN skill.eval_fixtures ELSE '[]'::jsonb END) = 0
       OR skill.content_sha256 !~ '^[0-9a-f]{64}$'
       OR jsonb_typeof(skill.promotion_evidence) <> 'object'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.promotion_evidence->'trace_ids') = 'array'
                                  THEN skill.promotion_evidence->'trace_ids' ELSE '[]'::jsonb END) = 0
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.promotion_evidence->'gate_verdicts') = 'array'
                                  THEN skill.promotion_evidence->'gate_verdicts' ELSE '[]'::jsonb END) = 0
       OR btrim(COALESCE(skill.body,'')) = '' THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle promoted skill lacks canonical versioned evidence';
    END IF;

    SELECT r.id, r.status, r.finished_at INTO exposure_run
      FROM public.agent_runs_stored r
     WHERE r.company_id=p_company_id AND r.id=p_exposure_run_id
     FOR SHARE;
    SELECT t.id, t.run_id, t.outcome, t.created_at, t.context_snapshot,
           t.skill_snapshot_skill_id, t.skill_snapshot_version,
           t.skill_snapshot_content_sha256,
           (SELECT count(*) FROM public.agent_run_trace_steps s WHERE s.trace_id=t.id) AS step_count
      INTO exposure_trace
      FROM public.agent_run_traces t
     WHERE t.company_id=p_company_id AND t.id=p_exposure_trace_id
     FOR SHARE;
    IF exposure_run.id IS NULL OR exposure_run.status <> 'success'
       OR exposure_run.finished_at IS NULL
       OR exposure_trace.id IS NULL
       OR exposure_trace.run_id IS DISTINCT FROM p_exposure_run_id
       OR exposure_trace.outcome <> 'success'
       OR exposure_trace.created_at <= promotion.verified_at
       OR exposure_trace.step_count = 0
       OR exposure_trace.skill_snapshot_skill_id IS DISTINCT FROM skill.id
       OR exposure_trace.skill_snapshot_version IS DISTINCT FROM skill.version
       OR exposure_trace.skill_snapshot_content_sha256 IS DISTINCT FROM skill.content_sha256
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'skill_id') IS DISTINCT FROM skill.id::TEXT
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'version') IS DISTINCT FROM skill.version
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'content_sha256') IS DISTINCT FROM skill.content_sha256 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle lacks exact next-run canonical skill exposure';
    END IF;

    SELECT e.id INTO exposure_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='canonical_skill_context_exposed'
       AND e.subject_type='agent_run' AND e.subject_id=p_exposure_run_id::TEXT
       AND (e.payload->>'trace_id')=p_exposure_trace_id::TEXT
       AND (e.payload->>'skill_id')=skill.id::TEXT
       AND (e.payload->>'version')=skill.version
       AND (e.payload->>'content_sha256')=skill.content_sha256
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    IF exposure_receipt IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle canonical skill exposure receipt is missing';
    END IF;

    SELECT e.id INTO proposal_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='trace_skill_proposed'
       AND e.subject_type='trace_skill_promotion' AND e.subject_id=p_promotion_id::TEXT
       AND e.payload->>'trace_id'=p_source_trace_id::TEXT
       AND e.payload->>'self_improvement_proposal_id'=p_proposal_id::TEXT
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO eval_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_proposal_replayed'
       AND e.subject_type='self_improvement_proposal' AND e.subject_id=p_proposal_id::TEXT
       AND e.payload#>>'{outcome,proposal_id}'=p_proposal_id::TEXT
       AND e.payload#>>'{outcome,eval_run_id}'=p_eval_run_id::TEXT
       AND e.payload#>>'{outcome,eval_pack_id}'=eval.pack_id::TEXT
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO ratchet_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_quality_ratchet_checked'
       AND e.subject_type='self_improvement_apply' AND e.subject_id=p_outcome_apply_id::TEXT
       AND e.payload->>'proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'ratchet_id'=p_ratchet_id::TEXT
       AND (e.payload->>'ratchet_bound')::NUMERIC=current_bound
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO outcome_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_effectiveness_checked'
       AND e.subject_type='self_improvement_apply' AND e.subject_id=p_outcome_apply_id::TEXT
       AND e.payload->>'proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'ratchet_id'=p_ratchet_id::TEXT
       AND (e.payload->>'ratchet_bound')::NUMERIC=current_bound
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO promotion_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='trace_skill_promoted'
       AND e.subject_type='trace_skill_promotion' AND e.subject_id=p_promotion_id::TEXT
       AND e.payload->>'trace_id'=p_source_trace_id::TEXT
       AND e.payload->>'self_improvement_proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'skill_id'=skill.id::TEXT
       AND e.payload->>'version'=skill.version
       AND e.payload->>'content_sha256'=skill.content_sha256
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    IF proposal_receipt IS NULL OR eval_receipt IS NULL OR ratchet_receipt IS NULL
       OR outcome_receipt IS NULL OR promotion_receipt IS NULL
       OR ratchet_receipt = outcome_receipt THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle system governance receipts are incomplete';
    END IF;

    evidence := jsonb_build_object(
        'schema','company_os.observed_self_improvement_cycle.v1',
        'source_run_id',p_source_run_id,
        'source_trace_id',p_source_trace_id,
        'failure_event_id',p_failure_event_id,
        'proposal_id',p_proposal_id,
        'eval_run_id',p_eval_run_id,
        'eval_pack_id',eval.pack_id,
        'ratchet_id',p_ratchet_id,
        'ratchet_bound',current_bound,
        'ratchet_passed',true,
        'promotion_id',p_promotion_id,
        'verifier',promotion.verifier,
        'promoted_skill_id',skill.id,
        'skill_slug',skill.slug,
        'skill_version',skill.version,
        'content_sha256',skill.content_sha256,
        'exposure_run_id',p_exposure_run_id,
        'exposure_trace_id',p_exposure_trace_id,
        'exposure_receipt_id',exposure_receipt,
        'outcome_apply_id',p_outcome_apply_id,
        'effectiveness_score',apply_row.effectiveness_score,
        'post_rate_7d',post_rate,
        'rollback_eligible',apply_row.rollback_eligible,
        'receipts',jsonb_build_object(
            'proposal',proposal_receipt,'eval',eval_receipt,
            'ratchet',ratchet_receipt,'promotion',promotion_receipt,
            'outcome',outcome_receipt)
    );
    evidence_digest := encode(sha256(convert_to(evidence::TEXT,'UTF8')),'hex');

    INSERT INTO public.governance_events_stored(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        final_receipt,p_company_id,'database:observed-si-finalizer',
        'observed_self_improvement_cycle_finalized','observed_si_cycle',cycle_id::TEXT,
        jsonb_build_object('schema','company_os.observed_self_improvement_cycle_finalized.v1',
                           'cycle_id',cycle_id,'evidence_digest',evidence_digest,
                           'evidence',evidence),'info','system'
    );

    INSERT INTO public.company_observed_si_cycles(
        id,company_id,source_run_id,source_trace_id,failure_event_id,proposal_id,
        eval_run_id,ratchet_id,promotion_id,promoted_skill_id,exposure_run_id,
        exposure_trace_id,exposure_receipt_id,outcome_apply_id,proposal_receipt_id,
        eval_receipt_id,ratchet_receipt_id,promotion_receipt_id,outcome_receipt_id,
        finalization_receipt_id,evidence,evidence_digest
    ) VALUES (
        cycle_id,p_company_id,p_source_run_id,p_source_trace_id,p_failure_event_id,
        p_proposal_id,p_eval_run_id,p_ratchet_id,p_promotion_id,skill.id,
        p_exposure_run_id,p_exposure_trace_id,exposure_receipt,p_outcome_apply_id,
        proposal_receipt,eval_receipt,ratchet_receipt,promotion_receipt,
        outcome_receipt,final_receipt,evidence,evidence_digest
    );
    RETURN cycle_id;
END;
$$;

-- review human authority attestation excludes model-backed agents.
CREATE OR REPLACE FUNCTION company_review_human_authority_insert_guard()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1
          FROM public.company_principal_tokens token
          JOIN public.company_agents agent
            ON agent.company_id=token.company_id AND agent.id=token.principal_id
          JOIN public.user_identities user_identity
            ON user_identity.company_id=token.company_id AND user_identity.id=NEW.user_identity_id
          JOIN public.company_role_bindings binding
            ON binding.company_id=token.company_id AND binding.id=NEW.role_binding_id
          JOIN public.company_roles role
            ON role.company_id=token.company_id AND role.id=binding.role_id
         WHERE token.company_id=NEW.company_id AND token.id=NEW.principal_token_id
           AND token.principal_kind='company_agent' AND token.principal_id=NEW.company_agent_id
           AND token.principal=NEW.principal_name AND token.token_hash=NEW.token_hash
           AND token.status='active' AND token.expires_at IS NOT DISTINCT FROM NEW.token_expires_at
           AND agent.name=NEW.principal_name AND lower(agent.role)=NEW.principal_role
           AND agent.status='active' AND agent.adapter_type IS NULL
           AND NEW.principal_role IN ('owner','admin')
           AND binding.principal_type='user'
           AND binding.principal_ref=user_identity.internal_user_id::text
           AND lower(role.role_key)=NEW.user_role_key
           AND NEW.user_role_key IN ('owner','admin')) THEN
        RAISE EXCEPTION 'review human authority must exactly attest live canonical identity and RBAC';
    END IF;
    RETURN NEW;
END $$;

-- live review human authority requires a human principal.
CREATE OR REPLACE FUNCTION company_review_live_human_owner_admin(
    p_company_id UUID, p_principal_token_id UUID, p_actor TEXT)
RETURNS BOOLEAN LANGUAGE sql VOLATILE AS $$
    SELECT EXISTS(
        SELECT 1
          FROM company_review_human_authorities human
          JOIN company_principal_tokens token
            ON token.company_id=human.company_id
           AND token.id=human.principal_token_id
           AND token.principal_id=human.company_agent_id
          JOIN company_agents agent
            ON agent.company_id=human.company_id
           AND agent.id=human.company_agent_id
          JOIN user_identities user_identity
            ON user_identity.company_id=human.company_id
           AND user_identity.id=human.user_identity_id
          JOIN company_role_bindings binding
            ON binding.company_id=human.company_id
           AND binding.id=human.role_binding_id
          JOIN company_roles role
            ON role.company_id=human.company_id
           AND role.id=binding.role_id
         WHERE human.company_id=p_company_id
           AND human.principal_token_id=p_principal_token_id
           AND human.principal_name=p_actor
           AND human.principal_role IN ('owner','admin')
           AND human.user_role_key IN ('owner','admin')
           AND token.principal_kind='company_agent'
           AND token.principal=human.principal_name
           AND token.token_hash=human.token_hash
           AND token.status='active'
           AND token.expires_at IS NOT DISTINCT FROM human.token_expires_at
           AND agent.name=human.principal_name
           AND lower(agent.role)=human.principal_role
           AND agent.status='active'
           AND agent.adapter_type IS NULL
           AND binding.principal_type='user'
           AND binding.principal_ref=user_identity.internal_user_id::text
           AND lower(role.role_key)=human.user_role_key
           AND (human.token_expires_at IS NULL OR human.token_expires_at>clock_timestamp())
           AND NOT EXISTS(
               SELECT 1 FROM company_review_human_authority_revocations revoked
                WHERE revoked.company_id=human.company_id
                  AND revoked.principal_token_id=human.principal_token_id)
    )
$$;

-- review human authority is revoked when the agent is model-backed.
CREATE OR REPLACE FUNCTION company_review_revoke_authority_on_agent_change()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE human public.company_review_human_authorities%ROWTYPE;
BEGIN
    FOR human IN SELECT * FROM public.company_review_human_authorities authority
                  WHERE authority.company_id=OLD.company_id
                    AND authority.company_agent_id=OLD.id
    LOOP
        IF TG_OP='DELETE' OR NEW.status<>'active'
           OR NEW.adapter_type IS NOT NULL
           OR NEW.name IS DISTINCT FROM human.principal_name
           OR lower(NEW.role) IS DISTINCT FROM human.principal_role
           OR lower(NEW.role) NOT IN ('owner','admin') THEN
            PERFORM public.company_review_revoke_human_authority(
                human.company_id,human.principal_token_id,'canonical-agent-trigger',
                'canonical agent changed after review authority attestation',
                jsonb_build_object('source','company_agents','operation',TG_OP));
        END IF;
    END LOOP;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

-- delegation bootstrap legacy seed requires a human owner.
CREATE OR REPLACE FUNCTION public.company_delegation_bootstrap_seed_legacy_v18(
    p_company_id UUID,
    p_owner TEXT,
    p_owner_id UUID,
    p_scopes TEXT[],
    p_metadata JSONB
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE affected BIGINT;
BEGIN
    IF p_scopes IS NULL OR array_length(p_scopes, 1) IS NULL THEN
        RETURN 0;
    END IF;
    IF EXISTS (SELECT 1 FROM unnest(p_scopes) AS s(scope)
                WHERE s.scope IS NULL OR s.scope = '*') THEN
        RAISE EXCEPTION
            'company_delegation_bootstrap_seed: global platform authority is never seedable'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_owner_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) = 'owner'
           AND a.adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION
            'company_delegation_bootstrap_seed: seed target must be the company''s active owner agent'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    INSERT INTO company_delegations
        (company_id, grantor, grantee, action_scope, expires_at, metadata,
         grantor_kind, grantor_id, grantee_kind, grantee_id)
    SELECT p_company_id, p_owner, p_owner, s.scope,
           now() + interval '720 hours',
           coalesce(p_metadata, '{}'::jsonb),
           'company_agent', p_owner_id, 'company_agent', p_owner_id
      FROM unnest(p_scopes) AS s(scope)
     WHERE NOT EXISTS (
        SELECT 1 FROM company_delegations d
         WHERE d.company_id = p_company_id
           AND d.grantee_kind = 'company_agent'
           AND d.grantee_id = p_owner_id
           AND d.action_scope = s.scope
           AND d.status = 'active'
           AND d.expires_at > clock_timestamp());
    GET DIAGNOSTICS affected = ROW_COUNT;
    RETURN affected;
END $$;

-- work-package policy bootstrap requires a human owner.
CREATE OR REPLACE FUNCTION company_work_package_policy_bootstrap(
    p_company_id UUID,
    p_owner_id UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_owner_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) = 'owner'
           AND a.adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION
            'company_work_package_policy_bootstrap: seed target must be the company''s active owner agent'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    UPDATE companies
       SET metadata = jsonb_set(
             COALESCE(metadata, '{}'::jsonb),
             '{work_package_policy}',
             COALESCE(metadata->'work_package_policy', '{}'::jsonb)
               || jsonb_build_object('require_principal_token', true,
                                     'enforce_delegation', true),
             true)
     WHERE id = p_company_id;
END $$;
