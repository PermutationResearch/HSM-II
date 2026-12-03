-- Separate, default-off exploration gates for memory retrieval, skill
-- injection, agent assignment, model choice, tool choice, and decomposition.
--
-- This is one storage/control ledger, not one policy or universal bandit.
-- Every row is tenant + choice-class scoped and binds a distinct versioned
-- action/context/reward/censoring/safety/identity/promotion contract. Approval
-- is append-only, expiring, separately authenticated, and grants no execution
-- or budget authority. Consequential variants must carry a settled run_fork.

ALTER TABLE company_os_run_forks
    ADD CONSTRAINT uq_run_forks_company_id UNIQUE(company_id,id);
ALTER TABLE company_os_run_forks
    DROP CONSTRAINT company_os_run_forks_parent_run_id_fkey,
    ADD CONSTRAINT company_os_run_forks_parent_tenant_fk
        FOREIGN KEY(company_id,parent_run_id) REFERENCES agent_runs(company_id,id);
ALTER TABLE company_os_run_fork_branches
    ADD CONSTRAINT uq_run_fork_branches_company_fork_id UNIQUE(company_id,fork_id,id);
ALTER TABLE company_flywheel_canary_admin_authorities
    ADD CONSTRAINT uq_flywheel_canary_admin_immutable_identity
        UNIQUE(company_id,principal_token_id,principal_id);

CREATE TABLE company_flywheel_choice_run_fork_gates (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    fork_id                  UUID NOT NULL,
    winner_branch_id         UUID NOT NULL,
    selected_by              TEXT NOT NULL,
    selected_by_principal_id UUID NOT NULL,
    selected_by_token_id     UUID NOT NULL,
    branch_evidence_digest   TEXT NOT NULL CHECK(branch_evidence_digest~'^[0-9a-f]{64}$'),
    receipt_id               UUID NOT NULL,
    created_at               TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_choice_run_fork_gate UNIQUE(company_id,fork_id),
    CONSTRAINT flywheel_choice_run_fork_gate_fork_fk
        FOREIGN KEY(company_id,fork_id)
        REFERENCES company_os_run_forks(company_id,id),
    CONSTRAINT flywheel_choice_run_fork_gate_winner_fk
        FOREIGN KEY(company_id,fork_id,winner_branch_id)
        REFERENCES company_os_run_fork_branches(company_id,fork_id,id),
    CONSTRAINT flywheel_choice_run_fork_gate_principal_fk
        FOREIGN KEY(company_id,selected_by_token_id,selected_by_principal_id)
        REFERENCES company_flywheel_canary_admin_authorities(
            company_id,principal_token_id,principal_id),
    CONSTRAINT flywheel_choice_run_fork_gate_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_choice_run_fork_gate_receipt_uniq UNIQUE(receipt_id)
);

CREATE TRIGGER flywheel_choice_run_fork_gate_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_choice_run_fork_gates
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_evidence_digest(
    p_company_id UUID,p_fork_id UUID
) RETURNS TEXT LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    branch_count BIGINT; valid_count BIGINT; baseline_count BIGINT;
    parent_run_id UUID; fork_point_sequence BIGINT;
    branch_evidence JSONB; baseline_evidence JSONB;
BEGIN
    SELECT fork.parent_run_id,fork.fork_point_sequence
      INTO parent_run_id,fork_point_sequence
      FROM public.company_os_run_forks fork
      JOIN public.agent_runs parent
        ON parent.company_id=fork.company_id AND parent.id=fork.parent_run_id
     WHERE fork.company_id=p_company_id AND fork.id=p_fork_id;
    IF NOT FOUND THEN RETURN NULL; END IF;
    SELECT count(*) INTO branch_count
      FROM public.company_os_run_fork_branches branch
     WHERE branch.fork_id=p_fork_id;
    SELECT count(*),count(DISTINCT ROW(
               evidence.repository_id,evidence.repository_generation,
               evidence.parent_workspace_slug,evidence.workspace_content_digest,
               evidence.parent_publication_id)),
           jsonb_agg(jsonb_build_object(
               'branchId',evidence.branch_id,'runId',evidence.branch_run_id,
               'terminalReceiptId',evidence.terminal_receipt_id,
               'terminalReceiptHash',evidence.terminal_receipt_hash,
               'workspaceSlug',evidence.workspace_slug,
               'workspaceContentDigest',evidence.workspace_content_digest,
               'budgetScope',evidence.budget_scope
           ) ORDER BY evidence.branch_id),
           jsonb_build_object(
               'repositoryId',min(evidence.repository_id::text),
               'repositoryGeneration',min(evidence.repository_generation),
               'parentWorkspaceSlug',min(evidence.parent_workspace_slug),
               'parentContentDigest',min(evidence.workspace_content_digest),
               'parentPublicationId',min(evidence.parent_publication_id::text))
      INTO valid_count,baseline_count,branch_evidence,baseline_evidence
      FROM (
        SELECT branch.id AS branch_id,branch.branch_run_id,branch.workspace_slug,
               branch.budget_scope,receipt.id AS terminal_receipt_id,
               receipt.receipt_hash AS terminal_receipt_hash,
               clone.content_digest AS workspace_content_digest,
               clone.repository_id,clone.repository_generation,
               clone.parent_workspace_slug,
               parent_publication.request_id AS parent_publication_id
          FROM public.company_os_run_fork_branches branch
          JOIN public.company_os_run_forks fork
            ON fork.company_id=branch.company_id AND fork.id=branch.fork_id
          JOIN public.agent_runs run
            ON run.company_id=branch.company_id AND run.id=branch.branch_run_id
           AND run.task_id IS NOT NULL AND run.status='success' AND run.finished_at IS NOT NULL
          JOIN public.tasks task
            ON task.company_id=run.company_id AND task.id=run.task_id
           AND task.state IN('done','closed') AND task.terminal_run_id=run.id
          JOIN LATERAL(
            SELECT terminal.id,terminal.sequence,terminal.receipt_hash
              FROM public.company_terminal_receipts terminal
             WHERE terminal.company_id=run.company_id AND terminal.run_id=run.id
               AND terminal.task_id=task.id
               AND terminal.terminal_generation=task.terminal_generation
               AND terminal.terminal_state=task.state
               AND terminal.receipt_kind='terminal_settled'
             ORDER BY terminal.sequence DESC LIMIT 1
          ) receipt ON true
          JOIN public.company_vcs_broker_workspace_clones clone
            ON clone.company_id=branch.company_id
           AND clone.clone_workspace_slug=branch.workspace_slug
           AND clone.task_id=run.task_id AND clone.run_id=run.id
           AND clone.state='created'
          JOIN LATERAL(
            SELECT publication.request_id
              FROM public.company_vcs_broker_publications publication
             WHERE publication.company_id=fork.company_id
               AND publication.run_id=fork.parent_run_id
               AND publication.repository_id=clone.repository_id
               AND publication.repository_generation=clone.repository_generation
               AND publication.workspace_slug=clone.parent_workspace_slug
               AND publication.content_digest=clone.content_digest
               AND publication.state='completed'
             ORDER BY publication.completed_at DESC,publication.request_id DESC LIMIT 1
          ) parent_publication ON true
         WHERE branch.company_id=p_company_id AND branch.fork_id=p_fork_id
           AND public.company_flywheel_verify_terminal_receipt_prefix(
                   p_company_id,receipt.sequence)
           AND EXISTS(
                SELECT 1 FROM public.company_vcs_broker_workspace_clone_events clone_event
                 WHERE clone_event.company_id=clone.company_id
                   AND clone_event.clone_workspace_slug=clone.clone_workspace_slug
                   AND clone_event.sequence=1 AND clone_event.kind='created')
           AND EXISTS(
                SELECT 1 FROM public.governance_events workspace_receipt
                 WHERE workspace_receipt.company_id=branch.company_id
                   AND workspace_receipt.origin='system'
                   AND workspace_receipt.action='run_fork_branch_workspace_provisioned'
                   AND workspace_receipt.subject_type='run_fork_branch'
                   AND workspace_receipt.subject_id=branch.id::text
                   AND workspace_receipt.payload->>'schema'='company_os.run_fork_branch_workspace.v1'
                   AND workspace_receipt.payload->>'branch_id'=branch.id::text
                   AND workspace_receipt.payload->>'clone_workspace_slug'=branch.workspace_slug
                   AND workspace_receipt.payload->>'clone_backend'=clone.clone_backend
                   AND workspace_receipt.payload->>'content_digest'=clone.content_digest)
      ) evidence;
    IF branch_count<2 OR valid_count<>branch_count OR baseline_count<>1 THEN RETURN NULL; END IF;
    RETURN encode(sha256(convert_to(jsonb_build_object(
        'schema','hsm.flywheel.choice-run-fork-evidence.v1',
        'companyId',p_company_id,'forkId',p_fork_id,
        'parentRunId',parent_run_id,'forkPointSequence',fork_point_sequence,
        'baseline',baseline_evidence,'branches',branch_evidence
    )::text,'UTF8')),'hex');
END $$;

CREATE OR REPLACE FUNCTION public.company_select_flywheel_choice_run_fork_winner(
    p_company_id UUID,p_principal_token TEXT,p_fork_id UUID,
    p_winner_branch_id UUID,p_rationale TEXT
) RETURNS TABLE(selected_winner_branch_id UUID,archived_branch_ids UUID[])
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD; existing_winner UUID;
    evidence_digest TEXT; gate_id UUID:=gen_random_uuid(); receipt_id UUID:=gen_random_uuid();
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
               WHERE branch.fork_id=p_fork_id
                 AND (branch.company_id<>p_company_id OR branch.state<>'executing')) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='all fork branches must be tenant-local and executing before gate selection';
    END IF;
    evidence_digest:=public.company_flywheel_choice_run_fork_evidence_digest(
        p_company_id,p_fork_id);
    IF evidence_digest IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='fork branches lack definitive settlement or isolated workspace evidence';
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
            'schema','company_os.run_fork_selection.v2','winnerBranchId',p_winner_branch_id,
            'archivedBranchIds',archived,'rationale',btrim(p_rationale),
            'authenticatedPrincipalId',auth.principal_id,
            'branchEvidenceDigest',evidence_digest,'authority','gate_selection_only'),
        'info','system',now_at);
    INSERT INTO public.company_flywheel_choice_run_fork_gates(
        id,company_id,fork_id,winner_branch_id,selected_by,selected_by_principal_id,
        selected_by_token_id,branch_evidence_digest,receipt_id,created_at
    ) VALUES(
        gate_id,p_company_id,p_fork_id,p_winner_branch_id,auth.actor,auth.principal_id,
        auth.token_id,evidence_digest,receipt_id,now_at);
    RETURN QUERY SELECT p_winner_branch_id,archived;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_gate_validate_receipt()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1 FROM public.governance_events event
         WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id
           AND event.origin='system' AND event.action='run_fork_selected'
           AND event.subject_type='run_fork' AND event.subject_id=NEW.fork_id::text
           AND event.actor=NEW.selected_by
           AND event.payload->>'schema'='company_os.run_fork_selection.v2'
           AND event.payload->>'winnerBranchId'=NEW.winner_branch_id::text
           AND event.payload->>'authenticatedPrincipalId'=NEW.selected_by_principal_id::text
           AND event.payload->>'branchEvidenceDigest'=NEW.branch_evidence_digest
           AND event.payload->>'authority'='gate_selection_only') THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='run_fork gate lacks exact authenticated system receipt';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER flywheel_choice_run_fork_gate_receipt_guard
BEFORE INSERT ON company_flywheel_choice_run_fork_gates
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_choice_run_fork_gate_validate_receipt();

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_class_contract(
    p_choice_class TEXT
) RETURNS JSONB LANGUAGE plpgsql IMMUTABLE STRICT
SET search_path=pg_catalog,public AS $$
DECLARE result JSONB;
BEGIN
    result:=CASE p_choice_class
    WHEN 'memory_retrieval' THEN jsonb_build_object(
        'choiceClass','memory_retrieval',
        'contractVersion','hsm.flywheel.memory_retrieval.contract.v1',
        'actionVersion','hsm.flywheel.memory_retrieval.action.memory-entry-version.v1',
        'contextVersion','hsm.flywheel.memory_retrieval.context.query-provenance-altitude.v1',
        'rewardVersion','hsm.flywheel.memory_retrieval.reward.verified-downstream-use.v1',
        'censoringVersion','hsm.flywheel.memory_retrieval.censoring.missing-use-explicit.v1',
        'safetyVersion','hsm.flywheel.memory_retrieval.safety.provenance-scope-altitude.v1',
        'identityVersion','hsm.flywheel.memory_retrieval.identity.memory-entry-version.v1',
        'promotionVersion','hsm.flywheel.memory_retrieval.promotion.v1',
        'authorityBoundary','advisory-memory-read-only',
        'budgetBoundary','context-token-budget',
        'requiresRunFork',false,'poolingScope','company_choice_class_only')
    WHEN 'skill_injection' THEN jsonb_build_object(
        'choiceClass','skill_injection',
        'contractVersion','hsm.flywheel.skill_injection.contract.v1',
        'actionVersion','hsm.flywheel.skill_injection.action.skill-version.v1',
        'contextVersion','hsm.flywheel.skill_injection.context.task-skill-evidence.v1',
        'rewardVersion','hsm.flywheel.skill_injection.reward.verified-task-outcome.v1',
        'censoringVersion','hsm.flywheel.skill_injection.censoring.missing-skill-exposure-explicit.v1',
        'safetyVersion','hsm.flywheel.skill_injection.safety.promoted-skill-capability-preserving.v1',
        'identityVersion','hsm.flywheel.skill_injection.identity.skill-content-hash-version.v1',
        'promotionVersion','hsm.flywheel.skill_injection.promotion.v1',
        'authorityBoundary','promoted-skills-only-no-self-promotion',
        'budgetBoundary','context-token-budget',
        'requiresRunFork',false,'poolingScope','company_choice_class_only')
    WHEN 'agent_assignment' THEN jsonb_build_object(
        'choiceClass','agent_assignment',
        'contractVersion','hsm.flywheel.agent_assignment.contract.v1',
        'actionVersion','hsm.flywheel.agent_assignment.action.company-agent-id.v1',
        'contextVersion','hsm.flywheel.agent_assignment.context.eligible-agent-capacity-evidence.v1',
        'rewardVersion','hsm.flywheel.agent_assignment.reward.definitive-settlement-quality-cost.v1',
        'censoringVersion','hsm.flywheel.agent_assignment.censoring.unsettled-run-explicit.v1',
        'safetyVersion','hsm.flywheel.agent_assignment.safety.admission-capability-hold-preserving.v1',
        'identityVersion','hsm.flywheel.agent_assignment.identity.company-agent-id-and-policy-version.v1',
        'promotionVersion','hsm.flywheel.agent_assignment.promotion.v1',
        'authorityBoundary','advisory-assignment-no-claim',
        'budgetBoundary','company-and-agent-spend-budgets',
        'requiresRunFork',false,'poolingScope','company_choice_class_only')
    WHEN 'model_choice' THEN jsonb_build_object(
        'choiceClass','model_choice',
        'contractVersion','hsm.flywheel.model_choice.contract.v1',
        'actionVersion','hsm.flywheel.model_choice.action.provider-model-version.v1',
        'contextVersion','hsm.flywheel.model_choice.context.data-classification-task-policy.v1',
        'rewardVersion','hsm.flywheel.model_choice.reward.verified-quality-latency-cost.v1',
        'censoringVersion','hsm.flywheel.model_choice.censoring.missing-provider-receipt-explicit.v1',
        'safetyVersion','hsm.flywheel.model_choice.safety.provider-allowlist-and-quality-floor.v1',
        'identityVersion','hsm.flywheel.model_choice.identity.provider-model-policy-version.v1',
        'promotionVersion','hsm.flywheel.model_choice.promotion.v1',
        'authorityBoundary','advisory-model-routing-only',
        'budgetBoundary','run-and-company-model-budget',
        'requiresRunFork',false,'poolingScope','company_choice_class_only')
    WHEN 'tool_choice' THEN jsonb_build_object(
        'choiceClass','tool_choice',
        'contractVersion','hsm.flywheel.tool_choice.contract.v1',
        'actionVersion','hsm.flywheel.tool_choice.action.tool-descriptor-version.v1',
        'contextVersion','hsm.flywheel.tool_choice.context.capability-sandbox-effect-context.v1',
        'rewardVersion','hsm.flywheel.tool_choice.reward.verified-tool-result-cost-latency.v1',
        'censoringVersion','hsm.flywheel.tool_choice.censoring.ambiguous-side-effect-explicit.v1',
        'safetyVersion','hsm.flywheel.tool_choice.safety.tool-registry-capability-sandbox.v1',
        'identityVersion','hsm.flywheel.tool_choice.identity.tool-schema-and-policy-version.v1',
        'promotionVersion','hsm.flywheel.tool_choice.promotion.v1',
        'authorityBoundary','advisory-tool-ranking-only',
        'budgetBoundary','tool-and-run-budget',
        'requiresRunFork',false,'poolingScope','company_choice_class_only')
    WHEN 'decomposition' THEN jsonb_build_object(
        'choiceClass','decomposition',
        'contractVersion','hsm.flywheel.decomposition.contract.v1',
        'actionVersion','hsm.flywheel.decomposition.action.run-fork-branch-id.v1',
        'contextVersion','hsm.flywheel.decomposition.context.parent-run-fork-evidence.v1',
        'rewardVersion','hsm.flywheel.decomposition.reward.gate-selected-branch-outcome.v1',
        'censoringVersion','hsm.flywheel.decomposition.censoring.unsettled-branch-explicit.v1',
        'safetyVersion','hsm.flywheel.decomposition.safety.isolated-workspace-budget-gate.v1',
        'identityVersion','hsm.flywheel.decomposition.identity.fork-branch-runtime-version.v1',
        'promotionVersion','hsm.flywheel.decomposition.promotion.v1',
        'authorityBoundary','run-fork-gate-only',
        'budgetBoundary','isolated-branch-budget-scopes',
        'requiresRunFork',true,'poolingScope','company_choice_class_only')
    ELSE NULL END;
    IF result IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='unknown flywheel choice class';
    END IF;
    RETURN result;
END $$;

CREATE TABLE company_flywheel_choice_class_policies (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    choice_class          TEXT NOT NULL,
    policy_version        TEXT NOT NULL,
    contract_snapshot     JSONB NOT NULL,
    contract_hash         TEXT NOT NULL,
    policy                JSONB NOT NULL,
    policy_hash           TEXT NOT NULL,
    evidence              JSONB NOT NULL,
    evidence_digest       TEXT NOT NULL,
    consequential         BOOLEAN NOT NULL DEFAULT false,
    run_fork_id           UUID,
    proposed_by           TEXT NOT NULL,
    proposed_by_principal_id UUID NOT NULL,
    proposed_by_token_id  UUID NOT NULL,
    receipt_id            UUID NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_choice_policy_company_id UNIQUE(company_id,id),
    CONSTRAINT uq_flywheel_choice_policy_company_class_id UNIQUE(company_id,id,choice_class),
    CONSTRAINT uq_flywheel_choice_policy_version
        UNIQUE(company_id,choice_class,policy_version),
    CONSTRAINT flywheel_choice_policy_class_chk CHECK(choice_class IN(
        'memory_retrieval','skill_injection','agent_assignment',
        'model_choice','tool_choice','decomposition')),
    CONSTRAINT flywheel_choice_policy_version_chk CHECK(
        btrim(policy_version)=policy_version AND char_length(policy_version) BETWEEN 1 AND 200),
    CONSTRAINT flywheel_choice_policy_contract_chk CHECK(
        contract_snapshot=public.company_flywheel_choice_class_contract(choice_class)
        AND contract_hash~'^[0-9a-f]{64}$'
        AND contract_hash=encode(sha256(convert_to(contract_snapshot::text,'UTF8')),'hex')),
    CONSTRAINT flywheel_choice_policy_document_chk CHECK(
        jsonb_typeof(policy)='object'
        AND btrim(COALESCE(policy->>'algorithm',''))<>''
        AND char_length(policy->>'algorithm')<=200
        AND jsonb_typeof(policy->'parameters')='object'
        AND policy=jsonb_build_object(
            'schema',contract_snapshot->>'promotionVersion',
            'choiceClass',choice_class,'policyVersion',policy_version,
            'contractHash',contract_hash,
            'poolingScope','company_choice_class_only',
            'changesAuthority',false,'changesBudgetBoundary',false,
            'algorithm',policy->>'algorithm','parameters',policy->'parameters')
        AND policy_hash~'^[0-9a-f]{64}$'
        AND policy_hash=encode(sha256(convert_to(policy::text,'UTF8')),'hex')),
    CONSTRAINT flywheel_choice_policy_evidence_chk CHECK(
        jsonb_typeof(evidence)='object'
        AND btrim(COALESCE(evidence->>'heldOutEvaluationRef',''))<>''
        AND btrim(COALESCE(evidence->>'identityResetRef',''))<>''
        AND btrim(COALESCE(evidence->>'budgetBoundaryRef',''))<>''
        AND btrim(COALESCE(evidence->>'safetyRef',''))<>''
        AND btrim(COALESCE(evidence->>'rollbackRef',''))<>''
        AND evidence=jsonb_build_object(
            'schema','hsm.flywheel.choice-class-evidence.v1',
            'choiceClass',choice_class,'policyVersion',policy_version,
            'contractHash',contract_hash,
            'heldOutEvaluationRef',evidence->>'heldOutEvaluationRef',
            'identityResetRef',evidence->>'identityResetRef',
            'budgetBoundaryRef',evidence->>'budgetBoundaryRef',
            'safetyRef',evidence->>'safetyRef',
            'rollbackRef',evidence->>'rollbackRef',
            'runForkId',to_jsonb(run_fork_id),
            'runForkGateReceiptId',to_jsonb(evidence->'runForkGateReceiptId'),
            'runForkEvidenceDigest',to_jsonb(evidence->'runForkEvidenceDigest'),
            'tenantPooling',false,'censoringExplicit',true,'rewardVersioned',true)
        AND evidence_digest~'^[0-9a-f]{64}$'
        AND evidence_digest=encode(sha256(convert_to(evidence::text,'UTF8')),'hex')),
    CONSTRAINT flywheel_choice_policy_fork_shape_chk CHECK(
        (choice_class='decomposition' AND consequential AND run_fork_id IS NOT NULL)
        OR (choice_class<>'decomposition' AND consequential AND run_fork_id IS NOT NULL)
        OR (choice_class<>'decomposition' AND NOT consequential AND run_fork_id IS NULL)),
    CONSTRAINT flywheel_choice_policy_fork_fk FOREIGN KEY(company_id,run_fork_id)
        REFERENCES company_os_run_forks(company_id,id),
    CONSTRAINT flywheel_choice_policy_principal_fk
        FOREIGN KEY(company_id,proposed_by_token_id,proposed_by_principal_id)
        REFERENCES company_flywheel_canary_admin_authorities(
            company_id,principal_token_id,principal_id),
    CONSTRAINT flywheel_choice_policy_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_choice_policy_receipt_uniq UNIQUE(receipt_id)
);

CREATE TABLE company_flywheel_choice_class_controls (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    choice_class          TEXT NOT NULL,
    policy_id             UUID NOT NULL,
    action                TEXT NOT NULL CHECK(action IN('approve','revoke')),
    supersedes_id         UUID,
    approval_expires_at   TIMESTAMPTZ,
    reason                TEXT NOT NULL CHECK(btrim(reason)<>'' AND char_length(reason)<=500),
    actor                 TEXT NOT NULL,
    actor_principal_id    UUID NOT NULL,
    actor_token_id        UUID NOT NULL,
    receipt_id            UUID NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_choice_control_company_id UNIQUE(company_id,id),
    CONSTRAINT uq_flywheel_choice_control_company_class_id UNIQUE(company_id,id,choice_class),
    CONSTRAINT flywheel_choice_control_class_chk CHECK(choice_class IN(
        'memory_retrieval','skill_injection','agent_assignment',
        'model_choice','tool_choice','decomposition')),
    CONSTRAINT flywheel_choice_control_shape_chk CHECK(
        (action='approve' AND supersedes_id IS NULL AND approval_expires_at>created_at)
        OR (action='revoke' AND supersedes_id IS NOT NULL AND approval_expires_at IS NULL)),
    CONSTRAINT flywheel_choice_control_policy_fk
        FOREIGN KEY(company_id,policy_id,choice_class)
        REFERENCES company_flywheel_choice_class_policies(company_id,id,choice_class),
    CONSTRAINT flywheel_choice_control_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id,choice_class)
        REFERENCES company_flywheel_choice_class_controls(company_id,id,choice_class),
    CONSTRAINT flywheel_choice_control_principal_fk
        FOREIGN KEY(company_id,actor_token_id,actor_principal_id)
        REFERENCES company_flywheel_canary_admin_authorities(
            company_id,principal_token_id,principal_id),
    CONSTRAINT flywheel_choice_control_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_choice_control_receipt_uniq UNIQUE(receipt_id)
);
CREATE UNIQUE INDEX uq_flywheel_choice_control_revoke_once
    ON company_flywheel_choice_class_controls(company_id,supersedes_id)
    WHERE supersedes_id IS NOT NULL;
CREATE INDEX idx_flywheel_choice_control_latest
    ON company_flywheel_choice_class_controls(company_id,choice_class,created_at DESC,id DESC);

CREATE TRIGGER flywheel_choice_policy_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_choice_class_policies
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();
CREATE TRIGGER flywheel_choice_control_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_choice_class_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_policy_validate_receipt()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1 FROM public.governance_events event
         WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id
           AND event.origin='system' AND event.action='flywheel_choice_class_policy_proposed'
           AND event.subject_type='flywheel_choice_policy' AND event.subject_id=NEW.id::text
           AND event.actor=NEW.proposed_by
           AND event.payload->>'policyId'=NEW.id::text
           AND event.payload->>'choiceClass'=NEW.choice_class
           AND event.payload->>'policyVersion'=NEW.policy_version
           AND event.payload->>'contractHash'=NEW.contract_hash
           AND event.payload->>'policyHash'=NEW.policy_hash
           AND event.payload->>'evidenceDigest'=NEW.evidence_digest
           AND event.payload->>'authenticatedPrincipalId'=NEW.proposed_by_principal_id::text
           AND event.payload->>'authority'='none_pending_separate_promotion'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='choice-class policy lacks exact system receipt';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER flywheel_choice_policy_receipt_guard
BEFORE INSERT ON company_flywheel_choice_class_policies
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_choice_policy_validate_receipt();

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_control_validate_receipt()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1 FROM public.governance_events event
         WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id
           AND event.origin='system'
           AND event.action=CASE WHEN NEW.action='approve'
                THEN 'flywheel_choice_class_policy_approved'
                ELSE 'flywheel_choice_class_policy_revoked' END
           AND event.subject_type='flywheel_choice_policy' AND event.subject_id=NEW.policy_id::text
           AND event.actor=NEW.actor
           AND event.payload->>'controlId'=NEW.id::text
           AND event.payload->>'choiceClass'=NEW.choice_class
           AND event.payload->>'policyId'=NEW.policy_id::text
           AND event.payload->>'authenticatedPrincipalId'=NEW.actor_principal_id::text
           AND event.payload->>'separateApprover'='true'
           AND event.payload->>'authority'='class-specific-advisory-only'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='choice-class control lacks exact system receipt';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER flywheel_choice_control_receipt_guard
BEFORE INSERT ON company_flywheel_choice_class_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_choice_control_validate_receipt();

CREATE OR REPLACE FUNCTION public.company_record_flywheel_choice_class_policy(
    p_company_id UUID,p_principal_token TEXT,p_choice_class TEXT,p_policy_version TEXT,
    p_policy JSONB,p_evidence JSONB,p_consequential BOOLEAN,p_run_fork_id UUID
) RETURNS public.company_flywheel_choice_class_policies
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD; contract JSONB;
    contract_digest TEXT; policy_value JSONB; policy_digest TEXT;
    evidence_value JSONB; evidence_hash TEXT;
    fork_gate_receipt_id UUID; fork_evidence_digest TEXT;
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
        SELECT gate.receipt_id,gate.branch_evidence_digest
          INTO fork_gate_receipt_id,fork_evidence_digest
          FROM public.company_flywheel_choice_run_fork_gates gate
          JOIN public.company_os_run_forks fork
            ON fork.company_id=gate.company_id AND fork.id=gate.fork_id
         WHERE gate.company_id=p_company_id AND gate.fork_id=p_run_fork_id
           AND fork.winner_branch_id=gate.winner_branch_id AND fork.selected_at IS NOT NULL
           AND gate.branch_evidence_digest=
               public.company_flywheel_choice_run_fork_evidence_digest(p_company_id,p_run_fork_id)
           AND NOT EXISTS(
                SELECT 1 FROM public.company_os_run_fork_branches branch
                 WHERE branch.fork_id=fork.id
                   AND (branch.company_id<>p_company_id OR branch.state='executing'
                        OR branch.settled_at IS NULL));
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='run_fork evidence must bind settled child runs, isolated workspaces, and an authenticated Gate receipt';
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
        'tenantPooling',false,
        'censoringExplicit',true,'rewardVersioned',true);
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
        auth.actor,auth.principal_id,auth.token_id,receipt_id,now_at
    ) RETURNING * INTO result;
    RETURN result;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_class_allowed(
    p_company_id UUID,p_choice_class TEXT,p_policy_id UUID,p_as_of TIMESTAMPTZ
) RETURNS BOOLEAN LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE target_policy_version TEXT;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    PERFORM public.company_flywheel_choice_class_contract(p_choice_class);
    SELECT policy.policy_version INTO target_policy_version
      FROM public.company_flywheel_choice_class_policies policy
     WHERE policy.company_id=p_company_id AND policy.choice_class=p_choice_class
       AND policy.id=p_policy_id;
    IF NOT FOUND THEN RETURN false; END IF;
    RETURN EXISTS(
        SELECT 1 FROM public.company_flywheel_choice_class_controls control
         WHERE control.company_id=p_company_id AND control.choice_class=p_choice_class
           AND control.policy_id=p_policy_id AND control.action='approve'
           AND control.approval_expires_at>p_as_of
           AND NOT EXISTS(
                SELECT 1 FROM public.company_flywheel_choice_class_controls later
                 WHERE later.company_id=control.company_id
                   AND later.choice_class=control.choice_class
                   AND (later.created_at,later.id)>(control.created_at,control.id))
           AND NOT EXISTS(SELECT 1 FROM public.company_flywheel_global_exploration_kills)
           AND NOT EXISTS(
                SELECT 1 FROM public.company_flywheel_exploration_kill_receipts kill
                 WHERE (kill.company_id=p_company_id AND kill.scope='company')
                    OR (kill.company_id=p_company_id AND kill.scope='policy'
                        AND kill.policy_version=target_policy_version))
    );
END $$;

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
               AND gate.branch_evidence_digest=
                   public.company_flywheel_choice_run_fork_evidence_digest(
                       p_company_id,policy.run_fork_id)
               AND NOT EXISTS(
                    SELECT 1 FROM public.company_os_run_fork_branches branch
                     WHERE branch.fork_id=fork.id
                       AND (branch.company_id<>p_company_id OR branch.state='executing'
                            OR branch.settled_at IS NULL))) THEN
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
        p_reason,auth.actor,auth.principal_id,auth.token_id,receipt_id,now_at
    ) RETURNING * INTO result;
    RETURN result;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_class_status(
    p_company_id UUID,p_as_of TIMESTAMPTZ
) RETURNS JSONB LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE result JSONB;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT jsonb_build_object(
        'schema','hsm.flywheel.choice-class-status.v1',
        'universalBandit',false,'crossTenantPooling',false,
        'classes',jsonb_agg(jsonb_build_object(
            'choiceClass',classes.choice_class,
            'contract',public.company_flywheel_choice_class_contract(classes.choice_class),
            'activePolicy',CASE WHEN active.allowed THEN jsonb_build_object(
                'policyId',active.policy_id,'policyVersion',active.policy_version,
                'policyHash',active.policy_hash,'approvalExpiresAt',active.approval_expires_at)
                ELSE NULL END) ORDER BY classes.ordinality))
      INTO result
      FROM unnest(ARRAY['memory_retrieval','skill_injection','agent_assignment',
                        'model_choice','tool_choice','decomposition'])
           WITH ORDINALITY AS classes(choice_class,ordinality)
      LEFT JOIN LATERAL(
        SELECT policy.id AS policy_id,policy.policy_version,policy.policy_hash,
               control.approval_expires_at,
               public.company_flywheel_choice_class_allowed(
                   p_company_id,classes.choice_class,policy.id,p_as_of) AS allowed
          FROM public.company_flywheel_choice_class_controls control
          JOIN public.company_flywheel_choice_class_policies policy
            ON policy.company_id=control.company_id AND policy.id=control.policy_id
         WHERE control.company_id=p_company_id AND control.choice_class=classes.choice_class
         ORDER BY control.created_at DESC,control.id DESC LIMIT 1
      ) active ON true;
    RETURN result;
END $$;

ALTER TABLE company_flywheel_choice_class_policies ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_choice_class_controls ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_choice_run_fork_gates ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_choice_class_policies
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_choice_class_controls
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_choice_run_fork_gates
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_choice_class_policies,
    company_flywheel_choice_class_controls,
    company_flywheel_choice_run_fork_gates FROM PUBLIC;
REVOKE INSERT,UPDATE,DELETE ON company_flywheel_choice_class_policies,
    company_flywheel_choice_class_controls,
    company_flywheel_choice_run_fork_gates FROM hsm_company_runtime,hsm_company_readonly;
GRANT SELECT ON company_flywheel_choice_class_policies,
    company_flywheel_choice_class_controls,
    company_flywheel_choice_run_fork_gates TO hsm_company_runtime,hsm_company_readonly;
REVOKE ALL ON FUNCTION
    public.company_flywheel_choice_class_contract(TEXT),
    public.company_flywheel_choice_run_fork_evidence_digest(UUID,UUID),
    public.company_select_flywheel_choice_run_fork_winner(UUID,TEXT,UUID,UUID,TEXT),
    public.company_record_flywheel_choice_class_policy(UUID,TEXT,TEXT,TEXT,JSONB,JSONB,BOOLEAN,UUID),
    public.company_apply_flywheel_choice_class_control(UUID,TEXT,TEXT,TEXT,UUID,TEXT,TIMESTAMPTZ),
    public.company_flywheel_choice_class_allowed(UUID,TEXT,UUID,TIMESTAMPTZ),
    public.company_flywheel_choice_class_status(UUID,TIMESTAMPTZ) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION
    public.company_flywheel_choice_class_contract(TEXT),
    public.company_select_flywheel_choice_run_fork_winner(UUID,TEXT,UUID,UUID,TEXT),
    public.company_record_flywheel_choice_class_policy(UUID,TEXT,TEXT,TEXT,JSONB,JSONB,BOOLEAN,UUID),
    public.company_apply_flywheel_choice_class_control(UUID,TEXT,TEXT,TEXT,UUID,TEXT,TIMESTAMPTZ),
    public.company_flywheel_choice_class_allowed(UUID,TEXT,UUID,TIMESTAMPTZ),
    public.company_flywheel_choice_class_status(UUID,TIMESTAMPTZ) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION
    public.company_flywheel_choice_class_contract(TEXT),
    public.company_flywheel_choice_class_status(UUID,TIMESTAMPTZ) TO hsm_company_readonly;

COMMENT ON TABLE company_flywheel_choice_class_policies IS
    'Append-only tenant/class-specific policy artifacts with separate versioned contracts; no universal bandit or execution authority.';
COMMENT ON TABLE company_flywheel_choice_class_controls IS
    'Append-only, expiring, separately authenticated per-choice-class approvals and revocations.';
COMMENT ON TABLE company_flywheel_choice_run_fork_gates IS
    'Authenticated Gate selections bound to definitive child-run settlement and broker-proven isolated workspaces.';
