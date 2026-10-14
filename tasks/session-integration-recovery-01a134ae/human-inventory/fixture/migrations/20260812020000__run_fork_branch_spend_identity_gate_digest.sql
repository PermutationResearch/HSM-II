-- Bind branch-scoped spend to the exact tenant, branch, run, and task
-- identity, then include an immutable spend snapshot in every new Gate
-- receipt. Existing Gate rows remain readable as legacy rows with a NULL
-- spend digest, but they cannot authorize a new consequential policy.

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM public.company_os_run_fork_branches branch
          JOIN public.agent_runs_stored run
            ON run.id = branch.branch_run_id
         WHERE branch.branch_run_id IS NOT NULL
           AND run.company_id <> branch.company_id
    ) THEN
        RAISE EXCEPTION 'existing fork branch run binding crosses company tenants';
    END IF;

    IF EXISTS (
        SELECT company_id, branch_run_id
          FROM public.company_os_run_fork_branches
         WHERE branch_run_id IS NOT NULL
         GROUP BY company_id, branch_run_id
        HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION 'existing fork branch run binding is not one-to-one';
    END IF;

    ALTER TABLE public.company_os_run_fork_branches
        DROP CONSTRAINT IF EXISTS company_os_run_fork_branches_branch_run_id_fkey;
END
$$;

ALTER TABLE public.company_os_run_fork_branches
    ADD CONSTRAINT company_os_run_fork_branch_company_run_fk
        FOREIGN KEY (company_id, branch_run_id)
        REFERENCES public.agent_runs_stored(company_id, id)
        ON DELETE RESTRICT,
    ADD CONSTRAINT company_os_run_fork_branch_company_id_id_run_uq
        UNIQUE (company_id, id, branch_run_id);

CREATE UNIQUE INDEX company_os_run_fork_branch_company_run_uq
    ON public.company_os_run_fork_branches(company_id, branch_run_id)
    WHERE branch_run_id IS NOT NULL;

ALTER TABLE public.spend_events
    ADD COLUMN run_fork_branch_id UUID;

UPDATE public.spend_events spend
   SET run_fork_branch_id = branch.id
  FROM public.company_os_run_fork_branches branch
 WHERE spend.company_id = branch.company_id
   AND spend.run_id = branch.branch_run_id
   AND spend.run_fork_branch_id IS NULL;

ALTER TABLE public.spend_events
    ADD CONSTRAINT spend_events_fork_branch_run_shape_chk
        CHECK (run_fork_branch_id IS NULL OR run_id IS NOT NULL),
    ADD CONSTRAINT spend_events_fork_branch_run_fk
        FOREIGN KEY (company_id, run_fork_branch_id, run_id)
        REFERENCES public.company_os_run_fork_branches(company_id, id, branch_run_id)
        ON DELETE RESTRICT;

CREATE INDEX spend_events_company_fork_branch_run_idx
    ON public.spend_events(company_id, run_fork_branch_id, run_id, created_at)
    WHERE run_fork_branch_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_run_fork_branch_run_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    run_company_id UUID;
    run_task_id UUID;
    intent_task_id UUID;
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch') THEN
        RETURN NEW;
    END IF;

    IF TG_OP = 'INSERT' THEN
        IF NEW.branch_run_id IS NOT NULL THEN
            RAISE EXCEPTION 'fork branch run identity must be bound by the canonical runtime'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'fork branch tenant identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.branch_run_id IS NOT DISTINCT FROM OLD.branch_run_id THEN
        RETURN NEW;
    END IF;

    IF OLD.branch_run_id IS NOT NULL THEN
        RAISE EXCEPTION 'fork branch run identity is immutable once bound'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.branch_run_id IS NULL THEN
        RAISE EXCEPTION 'fork branch run identity cannot be cleared'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.state <> 'executing' OR NEW.settled_at IS NOT NULL THEN
        RAISE EXCEPTION 'only an executing unsettled branch can acquire a run'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT run.company_id, run.task_id
      INTO run_company_id, run_task_id
      FROM public.agent_runs_stored run
     WHERE run.id = NEW.branch_run_id;
    IF NOT FOUND OR run_company_id <> NEW.company_id THEN
        RAISE EXCEPTION 'fork branch run must belong to the branch company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT intent.branch_task_id
      INTO intent_task_id
      FROM public.company_os_run_fork_branch_execution_intents intent
     WHERE intent.company_id = NEW.company_id
       AND intent.branch_id = NEW.id;
    IF FOUND AND run_task_id IS DISTINCT FROM intent_task_id THEN
        RAISE EXCEPTION 'fork branch run must belong to the exact prepared branch task'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_run_fork_branch_run_identity_guard
    ON public.company_os_run_fork_branches;
CREATE TRIGGER company_run_fork_branch_run_identity_guard
BEFORE INSERT OR UPDATE OF company_id, branch_run_id, state, settled_at
ON public.company_os_run_fork_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_branch_run_identity_guard();

CREATE OR REPLACE FUNCTION public.spend_events_validate_fork_branch_identity()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    branch_run_id UUID;
    branch_task_id UUID;
    branch_state TEXT;
    run_task_id UUID;
BEGIN
    IF TG_OP = 'UPDATE'
       AND (
           NEW.company_id IS DISTINCT FROM OLD.company_id
           OR NEW.task_id IS DISTINCT FROM OLD.task_id
           OR NEW.run_id IS DISTINCT FROM OLD.run_id
           OR NEW.run_fork_branch_id IS DISTINCT FROM OLD.run_fork_branch_id
       ) THEN
        RAISE EXCEPTION 'spend event tenant, task, run, and fork branch identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.run_fork_branch_id IS NULL THEN
        IF NEW.run_id IS NOT NULL AND EXISTS (
            SELECT 1
              FROM public.company_os_run_fork_branches branch
             WHERE branch.company_id = NEW.company_id
               AND branch.branch_run_id = NEW.run_id
        ) THEN
            RAISE EXCEPTION 'branch-scoped spend must carry the exact fork branch id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF NEW.run_id IS NULL THEN
        RAISE EXCEPTION 'fork branch spend requires a run id'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT branch.branch_run_id, branch.state
      INTO branch_run_id, branch_state
      FROM public.company_os_run_fork_branches branch
     WHERE branch.company_id = NEW.company_id
       AND branch.id = NEW.run_fork_branch_id;
    IF NOT FOUND OR branch_run_id IS DISTINCT FROM NEW.run_id THEN
        RAISE EXCEPTION 'spend event branch and run identity do not match'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF TG_OP = 'INSERT' AND branch_state <> 'executing' THEN
        RAISE EXCEPTION 'spend cannot be appended after fork branch settlement'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT run.task_id
      INTO run_task_id
      FROM public.agent_runs_stored run
     WHERE run.company_id = NEW.company_id
       AND run.id = NEW.run_id;
    IF NOT FOUND OR NEW.task_id IS DISTINCT FROM run_task_id THEN
        RAISE EXCEPTION 'fork branch spend must use the run task identity'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT intent.branch_task_id
      INTO branch_task_id
      FROM public.company_os_run_fork_branch_execution_intents intent
     WHERE intent.company_id = NEW.company_id
       AND intent.branch_id = NEW.run_fork_branch_id;
    IF FOUND AND NEW.task_id IS DISTINCT FROM branch_task_id THEN
        RAISE EXCEPTION 'fork branch spend must use the prepared branch task identity'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS spend_events_fork_branch_identity
    ON public.spend_events;
CREATE TRIGGER spend_events_fork_branch_identity
BEFORE INSERT OR UPDATE OF company_id, task_id, run_id, run_fork_branch_id
ON public.spend_events
FOR EACH ROW EXECUTE FUNCTION public.spend_events_validate_fork_branch_identity();

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'branchId', branch.id,
        'runId', branch.branch_run_id,
        'known', run.id IS NOT NULL AND run.finished_at IS NOT NULL
                 AND run.status <> 'settlement_pending',
        'resultWithheld', run.status = 'settlement_pending',
        'eventCount', CASE WHEN run.id IS NOT NULL AND run.finished_at IS NOT NULL
                                AND run.status <> 'settlement_pending'
                           THEN COALESCE(spend.event_count, 0) ELSE 0 END,
        'totalAmount', CASE WHEN run.id IS NOT NULL AND run.finished_at IS NOT NULL
                                  AND run.status <> 'settlement_pending'
                            THEN COALESCE(spend.total_amount, 0) ELSE NULL END,
        'byUnit', CASE WHEN run.id IS NOT NULL AND run.finished_at IS NOT NULL
                             AND run.status <> 'settlement_pending'
                       THEN COALESCE(spend.by_unit, '[]'::jsonb)
                       ELSE '[]'::jsonb END
    ) ORDER BY branch.created_at, branch.id), '[]'::jsonb)
      FROM public.company_os_run_fork_branches branch
      LEFT JOIN public.agent_runs run
        ON run.company_id = branch.company_id
       AND run.id = branch.branch_run_id
      LEFT JOIN LATERAL (
          SELECT count(*)::BIGINT AS event_count,
                 sum(event.unit_amount) AS total_amount,
                 jsonb_agg(jsonb_build_object(
                     'unit', event.unit,
                     'eventCount', event.unit_count,
                     'amount', event.unit_amount
                 ) ORDER BY event.unit) AS by_unit
            FROM (
                SELECT spend.unit,
                       count(*)::BIGINT AS unit_count,
                       sum(spend.amount) AS unit_amount
                  FROM public.spend_events spend
                 WHERE spend.company_id = branch.company_id
                   AND spend.run_fork_branch_id = branch.id
                   AND spend.run_id = branch.branch_run_id
                 GROUP BY spend.unit
            ) event
      ) spend ON TRUE
     WHERE branch.company_id = p_company_id
       AND branch.fork_id = p_fork_id
$$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_spend_evidence_digest(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS TEXT
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    branch_count BIGINT;
    settled_count BIGINT;
    evidence JSONB;
BEGIN
    SELECT count(*)::BIGINT,
           count(*) FILTER (
               WHERE run.id IS NOT NULL
                 AND run.finished_at IS NOT NULL
                 AND run.status <> 'settlement_pending'
           )::BIGINT
      INTO branch_count, settled_count
      FROM public.company_os_run_fork_branches branch
      LEFT JOIN public.agent_runs run
        ON run.company_id = branch.company_id
       AND run.id = branch.branch_run_id
     WHERE branch.company_id = p_company_id
       AND branch.fork_id = p_fork_id;
    IF branch_count < 2 OR settled_count <> branch_count THEN
        RETURN NULL;
    END IF;

    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'branchId', branch.id,
        'runId', branch.branch_run_id,
        'taskId', run.task_id,
        'budgetScope', branch.budget_scope,
        'events', COALESCE(events.rows, '[]'::jsonb)
    ) ORDER BY branch.id), '[]'::jsonb)
      INTO evidence
      FROM public.company_os_run_fork_branches branch
      JOIN public.agent_runs run
        ON run.company_id = branch.company_id
       AND run.id = branch.branch_run_id
      LEFT JOIN LATERAL (
          SELECT jsonb_agg(jsonb_build_object(
              'id', spend.id,
              'branchId', spend.run_fork_branch_id,
              'runId', spend.run_id,
              'taskId', spend.task_id,
              'kind', spend.kind,
              'amount', spend.amount,
              'unit', spend.unit,
              'externalRef', spend.external_ref,
              'meta', spend.meta,
              'createdAt', to_char(spend.created_at, 'YYYY-MM-DD"T"HH24:MI:SS.USOF')
          ) ORDER BY spend.id) AS rows
            FROM public.spend_events spend
           WHERE spend.company_id = branch.company_id
             AND spend.run_fork_branch_id = branch.id
             AND spend.run_id = branch.branch_run_id
      ) events ON TRUE
     WHERE branch.company_id = p_company_id
       AND branch.fork_id = p_fork_id;
    RETURN encode(sha256(convert_to(jsonb_build_object(
        'schema', 'hsm.flywheel.choice-run-fork-spend-evidence.v1',
        'companyId', p_company_id,
        'forkId', p_fork_id,
        'branches', evidence
    )::text, 'UTF8')), 'hex');
END
$$;

ALTER TABLE public.company_flywheel_choice_run_fork_gates
    ADD COLUMN spend_evidence_digest TEXT,
    ADD CONSTRAINT flywheel_choice_run_fork_gate_spend_digest_chk
        CHECK (spend_evidence_digest IS NULL OR spend_evidence_digest ~ '^[0-9a-f]{64}$');

CREATE OR REPLACE FUNCTION public.company_select_flywheel_choice_run_fork_winner(
    p_company_id UUID,p_principal_token TEXT,p_fork_id UUID,
    p_winner_branch_id UUID,p_rationale TEXT
) RETURNS TABLE(selected_winner_branch_id UUID,archived_branch_ids UUID[])
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD; existing_winner UUID;
    evidence_digest TEXT; spend_digest TEXT;
    gate_id UUID:=gen_random_uuid(); receipt_id UUID:=gen_random_uuid();
    archived UUID[];
BEGIN
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(
        p_company_id,p_principal_token,now_at);
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin gate selector required';
    END IF;
    IF btrim(COALESCE(p_rationale,''))='' OR char_length(p_rationale)>1000 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='gate selection requires a bounded rationale';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'),hashtext(p_company_id::text)
    );
    SELECT fork.winner_branch_id INTO existing_winner
      FROM public.company_os_run_forks fork
     WHERE fork.company_id=p_company_id AND fork.id=p_fork_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='run_fork not found for tenant';
    END IF;
    IF existing_winner IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='run_fork winner is already selected';
    END IF;
    IF EXISTS(SELECT 1 FROM public.company_os_run_fork_branches branch
               WHERE branch.company_id=p_company_id AND branch.fork_id=p_fork_id
                 AND branch.state<>'executing') THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='all fork branches must be tenant-local and executing before gate selection';
    END IF;
    evidence_digest:=public.company_flywheel_choice_run_fork_evidence_digest(
        p_company_id,p_fork_id);
    spend_digest:=public.company_flywheel_choice_run_fork_spend_evidence_digest(
        p_company_id,p_fork_id);
    IF evidence_digest IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='fork branches lack definitive settlement or isolated workspace evidence';
    END IF;
    IF spend_digest IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='fork branches lack settled run spend evidence';
    END IF;
    UPDATE public.company_os_run_fork_branches
       SET state='won',settled_at=now_at
     WHERE company_id=p_company_id AND fork_id=p_fork_id
       AND id=p_winner_branch_id AND state='executing';
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='winner is not an executing branch of this fork';
    END IF;
    WITH losers AS (
        UPDATE public.company_os_run_fork_branches
           SET state='archived',settled_at=now_at
         WHERE company_id=p_company_id AND fork_id=p_fork_id
           AND id<>p_winner_branch_id AND state='executing'
         RETURNING id
    ) SELECT array_agg(id ORDER BY id) INTO archived FROM losers;
    IF COALESCE(cardinality(archived),0)<1 THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='run_fork must settle at least two branches';
    END IF;
    UPDATE public.company_os_run_forks
       SET winner_branch_id=p_winner_branch_id,selection_rationale=btrim(p_rationale),selected_at=now_at
     WHERE company_id=p_company_id AND id=p_fork_id;
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,auth.actor,'run_fork_selected','run_fork',p_fork_id::text,
        jsonb_build_object(
            'schema','company_os.run_fork_selection.v3','winnerBranchId',p_winner_branch_id,
            'archivedBranchIds',archived,'rationale',btrim(p_rationale),
            'authenticatedPrincipalId',auth.principal_id,
            'branchEvidenceDigest',evidence_digest,'spendEvidenceDigest',spend_digest,
            'authority','gate_selection_only'),
        'info','system',now_at);
    INSERT INTO public.company_flywheel_choice_run_fork_gates(
        id,company_id,fork_id,winner_branch_id,selected_by,selected_by_principal_id,
        selected_by_token_id,branch_evidence_digest,spend_evidence_digest,receipt_id,created_at
    ) VALUES(
        gate_id,p_company_id,p_fork_id,p_winner_branch_id,auth.actor,auth.principal_id,
        auth.token_id,evidence_digest,spend_digest,receipt_id,now_at);
    RETURN QUERY SELECT p_winner_branch_id,archived;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_gate_validate_receipt()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF NEW.spend_evidence_digest IS NULL
       OR public.company_flywheel_choice_run_fork_evidence_digest(
              NEW.company_id,NEW.fork_id) IS DISTINCT FROM NEW.branch_evidence_digest
       OR public.company_flywheel_choice_run_fork_spend_evidence_digest(
              NEW.company_id,NEW.fork_id) IS DISTINCT FROM NEW.spend_evidence_digest
       OR NOT EXISTS(
        SELECT 1 FROM public.governance_events event
         WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id
           AND event.origin='system' AND event.action='run_fork_selected'
           AND event.subject_type='run_fork' AND event.subject_id=NEW.fork_id::text
           AND event.actor=NEW.selected_by
           AND event.payload->>'schema'='company_os.run_fork_selection.v3'
           AND event.payload->>'winnerBranchId'=NEW.winner_branch_id::text
           AND event.payload->>'authenticatedPrincipalId'=NEW.selected_by_principal_id::text
           AND event.payload->>'branchEvidenceDigest'=NEW.branch_evidence_digest
           AND event.payload->>'spendEvidenceDigest'=NEW.spend_evidence_digest
           AND event.payload->>'authority'='gate_selection_only') THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='run_fork gate lacks exact fresh dual-digest authenticated system receipt';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION public.company_select_flywheel_choice_run_fork_winner_with_spend(
    p_company_id UUID,p_principal_token TEXT,p_fork_id UUID,
    p_winner_branch_id UUID,p_rationale TEXT
) RETURNS TABLE(selected_winner_branch_id UUID, archived_branch_ids UUID[])
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    RETURN QUERY SELECT selected.selected_winner_branch_id, selected.archived_branch_ids
      FROM public.company_select_flywheel_choice_run_fork_winner(
          p_company_id,p_principal_token,p_fork_id,p_winner_branch_id,p_rationale
      ) AS selected;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_flywheel_choice_class_policy(
    p_company_id UUID,p_principal_token TEXT,p_choice_class TEXT,p_policy_version TEXT,
    p_policy JSONB,p_evidence JSONB,p_consequential BOOLEAN,p_run_fork_id UUID
) RETURNS public.company_flywheel_choice_class_policies
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD; contract JSONB;
    contract_digest TEXT; policy_value JSONB; policy_digest TEXT;
    evidence_value JSONB; evidence_hash TEXT;
    fork_gate_receipt_id UUID; fork_evidence_digest TEXT; fork_spend_digest TEXT;
    policy_id UUID:=gen_random_uuid(); receipt_id UUID:=gen_random_uuid();
    result public.company_flywheel_choice_class_policies%ROWTYPE;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(p_company_id,p_principal_token,now_at);
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required'; END IF;
    contract:=public.company_flywheel_choice_class_contract(p_choice_class);
    IF btrim(COALESCE(p_policy_version,''))='' OR char_length(p_policy_version)>200
       OR p_policy_version<>btrim(p_policy_version) OR jsonb_typeof(p_policy)<>'object'
       OR btrim(COALESCE(p_policy->>'algorithm',''))='' OR char_length(p_policy->>'algorithm')>200
       OR jsonb_typeof(p_policy->'parameters')<>'object'
       OR jsonb_typeof(p_evidence)<>'object'
       OR btrim(COALESCE(p_evidence->>'heldOutEvaluationRef',''))=''
       OR btrim(COALESCE(p_evidence->>'identityResetRef',''))=''
       OR btrim(COALESCE(p_evidence->>'budgetBoundaryRef',''))=''
       OR btrim(COALESCE(p_evidence->>'safetyRef',''))=''
       OR btrim(COALESCE(p_evidence->>'rollbackRef',''))='' THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid choice-class policy'; END IF;
    IF (p_choice_class='decomposition' OR p_consequential) AND p_run_fork_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='consequential choice policy requires selected run_fork evidence'; END IF;
    IF p_choice_class<>'decomposition' AND NOT p_consequential AND p_run_fork_id IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='non-consequential choice policy cannot claim run_fork evidence'; END IF;
    IF p_run_fork_id IS NOT NULL THEN
        SELECT gate.receipt_id,gate.branch_evidence_digest,gate.spend_evidence_digest
          INTO fork_gate_receipt_id,fork_evidence_digest,fork_spend_digest
          FROM public.company_flywheel_choice_run_fork_gates gate
          JOIN public.company_os_run_forks fork
            ON fork.company_id=gate.company_id AND fork.id=gate.fork_id
         WHERE gate.company_id=p_company_id AND gate.fork_id=p_run_fork_id
           AND fork.winner_branch_id=gate.winner_branch_id AND fork.selected_at IS NOT NULL
           AND gate.branch_evidence_digest=
               public.company_flywheel_choice_run_fork_evidence_digest(p_company_id,p_run_fork_id)
           AND gate.spend_evidence_digest=
               public.company_flywheel_choice_run_fork_spend_evidence_digest(p_company_id,p_run_fork_id)
           AND gate.spend_evidence_digest IS NOT NULL
           AND NOT EXISTS(
                SELECT 1 FROM public.company_os_run_fork_branches branch
                 WHERE branch.company_id=fork.company_id AND branch.fork_id=fork.id
                   AND (branch.state='executing' OR branch.settled_at IS NULL));
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='run_fork evidence must bind settled child runs, isolated workspaces, and fresh dual-digest Gate evidence';
        END IF;
    END IF;
    contract_digest:=encode(sha256(convert_to(contract::text,'UTF8')),'hex');
    policy_value:=jsonb_build_object(
        'schema',contract->>'promotionVersion','choiceClass',p_choice_class,
        'policyVersion',p_policy_version,'contractHash',contract_digest,
        'poolingScope','company_choice_class_only','changesAuthority',false,
        'changesBudgetBoundary',false,'algorithm',p_policy->>'algorithm',
        'parameters',p_policy->'parameters');
    policy_digest:=encode(sha256(convert_to(policy_value::text,'UTF8')),'hex');
    evidence_value:=jsonb_build_object(
        'schema','hsm.flywheel.choice-class-evidence.v1','choiceClass',p_choice_class,
        'policyVersion',p_policy_version,'contractHash',contract_digest,
        'heldOutEvaluationRef',p_evidence->>'heldOutEvaluationRef',
        'identityResetRef',p_evidence->>'identityResetRef',
        'budgetBoundaryRef',p_evidence->>'budgetBoundaryRef',
        'safetyRef',p_evidence->>'safetyRef','rollbackRef',p_evidence->>'rollbackRef',
        'runForkId',to_jsonb(p_run_fork_id),
        'runForkGateReceiptId',to_jsonb(fork_gate_receipt_id),
        'runForkEvidenceDigest',to_jsonb(fork_evidence_digest),
        'runForkSpendEvidenceDigest',to_jsonb(fork_spend_digest),
        'tenantPooling',false,'censoringExplicit',true,'rewardVersioned',true);
    evidence_hash:=encode(sha256(convert_to(evidence_value::text,'UTF8')),'hex');
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.choice-class.v1'),
                                  hashtext(p_company_id::text||':'||p_choice_class));
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,auth.actor,'flywheel_choice_class_policy_proposed',
        'flywheel_choice_policy',policy_id::text,jsonb_build_object(
            'schema','hsm.flywheel.choice-class-policy-receipt.v1','policyId',policy_id,
            'choiceClass',p_choice_class,'policyVersion',p_policy_version,
            'contractHash',contract_digest,'policyHash',policy_digest,
            'evidenceDigest',evidence_hash,'consequential',p_consequential,
            'runForkId',p_run_fork_id,'authenticatedPrincipalId',auth.principal_id,
            'authority','none_pending_separate_promotion'),'info','system',now_at);
    INSERT INTO public.company_flywheel_choice_class_policies(
        id,company_id,choice_class,policy_version,contract_snapshot,contract_hash,
        policy,policy_hash,evidence,evidence_digest,consequential,run_fork_id,
        proposed_by,proposed_by_principal_id,proposed_by_token_id,receipt_id,created_at
    ) VALUES(
        policy_id,p_company_id,p_choice_class,p_policy_version,contract,contract_digest,
        policy_value,policy_digest,evidence_value,evidence_hash,p_consequential,p_run_fork_id,
        auth.actor,auth.principal_id,auth.token_id,receipt_id,now_at)
    RETURNING * INTO result;
    RETURN result;
END
$$;

CREATE OR REPLACE FUNCTION public.company_apply_flywheel_choice_class_control(
    p_company_id UUID,p_principal_token TEXT,p_action TEXT,p_choice_class TEXT,
    p_policy_id UUID,p_reason TEXT,p_approval_expires_at TIMESTAMPTZ
) RETURNS public.company_flywheel_choice_class_controls
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD;
    policy public.company_flywheel_choice_class_policies%ROWTYPE;
    latest public.company_flywheel_choice_class_controls%ROWTYPE;
    control_id UUID:=gen_random_uuid(); receipt_id UUID:=gen_random_uuid();
    supersedes UUID; result public.company_flywheel_choice_class_controls%ROWTYPE;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(p_company_id,p_principal_token,now_at);
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required'; END IF;
    PERFORM public.company_flywheel_choice_class_contract(p_choice_class);
    IF p_action NOT IN('approve','revoke') OR btrim(COALESCE(p_reason,''))=''
       OR char_length(p_reason)>500 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid choice-class control'; END IF;
    PERFORM pg_advisory_xact_lock_shared(hashtext('hsm.flywheel.exploration-global-control.v1'),0);
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.choice-class.v1'),
                                  hashtext(p_company_id::text||':'||p_choice_class));
    SELECT * INTO policy FROM public.company_flywheel_choice_class_policies
     WHERE company_id=p_company_id AND choice_class=p_choice_class AND id=p_policy_id FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='choice-class policy not found for tenant and class'; END IF;
    SELECT * INTO latest FROM public.company_flywheel_choice_class_controls
     WHERE company_id=p_company_id AND choice_class=p_choice_class
     ORDER BY created_at DESC,id DESC LIMIT 1;
    IF p_action='approve' THEN
        IF policy.proposed_by_principal_id=auth.principal_id THEN
            RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='separate authenticated choice-class approver required'; END IF;
        IF p_approval_expires_at IS NULL OR p_approval_expires_at<=now_at
           OR p_approval_expires_at>now_at+interval '7 days' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='choice-class approval must expire within seven days'; END IF;
        IF FOUND AND latest.action='approve' AND latest.approval_expires_at>now_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='choice class already has an active policy'; END IF;
        IF policy.run_fork_id IS NOT NULL AND NOT EXISTS(
            SELECT 1 FROM public.company_flywheel_choice_run_fork_gates gate
            JOIN public.company_os_run_forks fork
              ON fork.company_id=gate.company_id AND fork.id=gate.fork_id
             WHERE gate.company_id=p_company_id AND gate.fork_id=policy.run_fork_id
               AND fork.winner_branch_id=gate.winner_branch_id AND fork.selected_at IS NOT NULL
               AND gate.receipt_id::text=policy.evidence->>'runForkGateReceiptId'
               AND gate.branch_evidence_digest=policy.evidence->>'runForkEvidenceDigest'
               AND gate.spend_evidence_digest=policy.evidence->>'runForkSpendEvidenceDigest'
               AND gate.branch_evidence_digest=
                   public.company_flywheel_choice_run_fork_evidence_digest(p_company_id,policy.run_fork_id)
               AND gate.spend_evidence_digest=
                   public.company_flywheel_choice_run_fork_spend_evidence_digest(p_company_id,policy.run_fork_id)
               AND gate.spend_evidence_digest IS NOT NULL
               AND NOT EXISTS(
                    SELECT 1 FROM public.company_os_run_fork_branches branch
                     WHERE branch.company_id=fork.company_id AND branch.fork_id=fork.id
                       AND (branch.state='executing' OR branch.settled_at IS NULL))) THEN
            RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='run_fork evidence is no longer gate-settled'; END IF;
        supersedes:=NULL;
    ELSE
        IF p_approval_expires_at IS NOT NULL OR NOT FOUND OR latest.action<>'approve'
           OR latest.policy_id<>p_policy_id OR latest.approval_expires_at<=now_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='no active matching choice-class policy exists'; END IF;
        supersedes:=latest.id;
    END IF;
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,auth.actor,
        CASE WHEN p_action='approve' THEN 'flywheel_choice_class_policy_approved'
             ELSE 'flywheel_choice_class_policy_revoked' END,
        'flywheel_choice_policy',p_policy_id::text,jsonb_build_object(
            'schema','hsm.flywheel.choice-class-control.v1','controlId',control_id,
            'action',p_action,'choiceClass',p_choice_class,'policyId',p_policy_id,
            'policyVersion',policy.policy_version,'policyHash',policy.policy_hash,
            'supersedesId',supersedes,'approvalExpiresAt',p_approval_expires_at,
            'reason',p_reason,'authenticatedPrincipalId',auth.principal_id,
            'separateApprover',true,'authority','class-specific-advisory-only'),
        'warning','system',now_at);
    INSERT INTO public.company_flywheel_choice_class_controls(
        id,company_id,choice_class,policy_id,action,supersedes_id,approval_expires_at,
        reason,actor,actor_principal_id,actor_token_id,receipt_id,created_at
    ) VALUES(
        control_id,p_company_id,p_choice_class,p_policy_id,p_action,supersedes,
        CASE WHEN p_action='approve' THEN p_approval_expires_at ELSE NULL END,
        p_reason,auth.actor,auth.principal_id,auth.token_id,receipt_id,now_at)
    RETURNING * INTO result;
    RETURN result;
END
$$;

REVOKE ALL ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence_digest(UUID, UUID)
    FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence_digest(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence_digest(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON COLUMN public.company_flywheel_choice_run_fork_gates.spend_evidence_digest IS
    'Fresh immutable digest of the exact tenant/branch/run spend rows used by the Gate; NULL marks a legacy pre-dual-digest receipt.';
