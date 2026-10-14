-- Synchronize the three authoritative SQL rechecks with the host AG-6 policy.
-- External writes and communications require exact human approval even when
-- tenant policy and extension manifest permit them. CREATE OR REPLACE retains
-- existing function owners and grants; historical migration checksums remain intact.

CREATE OR REPLACE FUNCTION public.company_extension_effect_challenge_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE
    observed_at TIMESTAMPTZ := clock_timestamp();
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_task_digest TEXT;
    current_core_decision TEXT;
    expected_policy_input JSONB;
    expected_policy_input_digest TEXT;
BEGIN
    IF TG_OP='DELETE' THEN
        RAISE EXCEPTION 'extension effect policy challenges cannot be deleted';
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.challenge_id,NEW.company_id,NEW.authority_token_id,
               NEW.extension_row_id,NEW.principal_id,NEW.task_id,NEW.run_id,
               NEW.invocation_id,NEW.operation_id,NEW.extension_id,
               NEW.extension_version,NEW.capability,NEW.effect,NEW.resource_scope,
               NEW.idempotency_key,NEW.input_digest,NEW.prepared_effect,
               NEW.effect_envelope,NEW.policy_input,NEW.policy_input_digest,
               NEW.tenant_policy_state_version,NEW.tenant_policy_digest,
               NEW.task_authority_digest,NEW.task_authority_state,
               NEW.task_authority_requires_human,NEW.task_authority_updated_at,
               NEW.core_decision,NEW.tenant_decision,NEW.extension_requirement,
               NEW.task_decision,NEW.expires_at,NEW.created_at)
           IS DISTINCT FROM
           ROW(OLD.challenge_id,OLD.company_id,OLD.authority_token_id,
               OLD.extension_row_id,OLD.principal_id,OLD.task_id,OLD.run_id,
               OLD.invocation_id,OLD.operation_id,OLD.extension_id,
               OLD.extension_version,OLD.capability,OLD.effect,OLD.resource_scope,
               OLD.idempotency_key,OLD.input_digest,OLD.prepared_effect,
               OLD.effect_envelope,OLD.policy_input,OLD.policy_input_digest,
               OLD.tenant_policy_state_version,OLD.tenant_policy_digest,
               OLD.task_authority_digest,OLD.task_authority_state,
               OLD.task_authority_requires_human,OLD.task_authority_updated_at,
               OLD.core_decision,OLD.tenant_decision,OLD.extension_requirement,
               OLD.task_decision,OLD.expires_at,OLD.created_at)
           OR OLD.consumed_at IS NOT NULL
           OR OLD.invalidated_at IS NOT NULL THEN
            RAISE EXCEPTION 'extension effect policy challenge identity is immutable';
        END IF;
        IF NOT (
            (OLD.policy_advice IS NULL
             AND OLD.policy_advice_digest IS NULL
             AND NEW.policy_advice IS NOT NULL
             AND NEW.policy_advice_digest IS NOT NULL
             AND NEW.consumed_at IS NOT DISTINCT FROM OLD.consumed_at
             AND NEW.invalidated_at IS NOT DISTINCT FROM OLD.invalidated_at
             AND NEW.invalidation_reason IS NOT DISTINCT FROM OLD.invalidation_reason)
            OR
            (OLD.policy_advice IS NOT NULL
             AND NEW.policy_advice IS NOT DISTINCT FROM OLD.policy_advice
             AND NEW.policy_advice_digest IS NOT DISTINCT FROM OLD.policy_advice_digest
             AND OLD.consumed_at IS NULL
             AND NEW.consumed_at IS NOT NULL
             AND NEW.invalidated_at IS NULL
             AND NEW.invalidation_reason IS NULL)
            OR
            (NEW.policy_advice IS NOT DISTINCT FROM OLD.policy_advice
             AND NEW.policy_advice_digest IS NOT DISTINCT FROM OLD.policy_advice_digest
             AND NEW.consumed_at IS NULL
             AND OLD.invalidated_at IS NULL
             AND NEW.invalidated_at IS NOT NULL
             AND NEW.invalidation_reason IS NOT NULL)
        ) THEN
            RAISE EXCEPTION 'extension effect policy challenge transition is invalid';
        END IF;
        RETURN NEW;
    END IF;

    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NEW.policy_advice IS NOT NULL OR NEW.policy_advice_digest IS NOT NULL
       OR NEW.consumed_at IS NOT NULL OR NEW.invalidated_at IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='new extension effect policy challenge must be unbound and active';
    END IF;
    IF NEW.expires_at<=observed_at OR NEW.expires_at>observed_at+interval '5 minutes' THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy challenge expiry is invalid';
    END IF;
    IF jsonb_typeof(NEW.effect_envelope)<>'object'
       OR NOT NEW.effect_envelope ?& ARRAY[
           'schema','extensionId','extensionVersion','companyId','invocationId',
           'operationId','capability','effect','resource','state',
           'idempotencyKey','inputDigest','preparedEffect','verification',
           'failure','occurredAt'
       ]
       OR NEW.effect_envelope->>'schema'<>'hsm.extension.effect.v1'
       OR (NEW.effect_envelope->>'companyId')::UUID<>NEW.company_id
       OR (NEW.effect_envelope->>'invocationId')::UUID<>NEW.invocation_id
       OR (NEW.effect_envelope->>'operationId')::UUID<>NEW.operation_id
       OR NEW.effect_envelope->>'extensionId'<>NEW.extension_id
       OR NEW.effect_envelope->>'extensionVersion'<>NEW.extension_version
       OR NEW.effect_envelope->>'capability'<>NEW.capability
       OR NEW.effect_envelope->>'effect'<>NEW.effect
       OR NEW.effect_envelope->'resource'<>NEW.resource_scope
       OR NEW.effect_envelope->>'state'<>'prepared'
       OR NEW.effect_envelope->>'idempotencyKey'<>NEW.idempotency_key
       OR NEW.effect_envelope->>'inputDigest'<>NEW.input_digest
       OR NEW.effect_envelope->'preparedEffect'<>NEW.prepared_effect
       OR NULLIF(NEW.effect_envelope->>'taskId','')::UUID IS DISTINCT FROM NEW.task_id
       OR NULLIF(NEW.effect_envelope->>'runId','')::UUID IS DISTINCT FROM NEW.run_id
       OR NEW.effect_envelope ? 'externalReference'
       OR NEW.effect_envelope->'verification'<>'{}'::JSONB
       OR NEW.effect_envelope->'failure'<>'{}'::JSONB
       OR (SELECT count(*) FROM jsonb_object_keys(NEW.effect_envelope))
          <> 16 + (CASE WHEN NEW.task_id IS NULL THEN 0 ELSE 1 END)
                + (CASE WHEN NEW.run_id IS NULL THEN 0 ELSE 1 END) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect challenge envelope is not exact';
    END IF;
    PERFORM (NEW.effect_envelope->>'occurredAt')::TIMESTAMPTZ;
    IF NOT public.company_extension_effect_authority_valid(
        NEW.company_id,NEW.authority_token_id,NEW.extension_row_id,
        NEW.principal_id,NEW.task_id,NEW.run_id,NEW.extension_id,
        NEW.extension_version,NEW.capability,NEW.effect,NEW.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge authority is stale or mismatched';
    END IF;

    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,
           current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=NEW.company_id
       AND policy.capability=NEW.capability AND policy.effect=NEW.effect
     FOR SHARE;
    IF NOT FOUND OR current_tenant_policy_digest IS DISTINCT FROM
       'sha256:' || encode(digest(convert_to(
           public.company_extension_canonical_json(jsonb_build_object(
               'schema','hsm.company_os.extension_effect_policy.v1',
               'companyId',NEW.company_id,'capability',NEW.capability,
               'effect',NEW.effect,'decision',current_tenant_decision
           )),'UTF8'),'sha256'),'hex') THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect tenant policy projection is invalid';
    END IF;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}',
                         'policy_controlled')
               WHEN 'always' THEN 'require_human_approval'
               WHEN 'never' THEN 'allow'
               WHEN 'policy_controlled' THEN 'allow'
               ELSE 'deny' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=NEW.extension_row_id AND extension.company_id=NEW.company_id
       AND extension.status='trusted'
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect trusted manifest authority is missing';
    END IF;
    IF NEW.task_id IS NULL THEN
        current_task_decision := 'allow';
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny' END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=NEW.company_id AND task.id=NEW.task_id
         FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect task authority is missing';
        END IF;
        current_task_digest := 'sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(jsonb_build_object(
                'taskId',NEW.task_id,'state',current_task_state,
                'requiresHuman',current_task_requires_human,
                'updatedAtMicros',
                    (extract(epoch FROM current_task_updated_at)*1000000)::BIGINT
            )),'UTF8'),'sha256'),'hex');
    END IF;
    current_core_decision := CASE NEW.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'external_mutation' THEN 'require_human_approval'
        WHEN 'communication_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    expected_policy_input := jsonb_strip_nulls(jsonb_build_object(
        'schema','hsm.extension.policy_input.v1','companyId',NEW.company_id,
        'taskId',NEW.task_id,'runId',NEW.run_id,'invocationId',NEW.invocation_id,
        'operationId',NEW.operation_id,'extensionId',NEW.extension_id,
        'extensionVersion',NEW.extension_version,'capability',NEW.capability,
        'effect',NEW.effect,'resource',NEW.resource_scope,
        'idempotencyKeyDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(to_jsonb(NEW.idempotency_key)),
            'UTF8'),'sha256'),'hex'),
        'effectInputDigest',NEW.input_digest,
        'preparedEffectDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(NEW.prepared_effect),
            'UTF8'),'sha256'),'hex'),
        'effectEnvelopeDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(NEW.effect_envelope),
            'UTF8'),'sha256'),'hex'),
        'tenantPolicyStateVersion',current_tenant_state_version,
        'tenantPolicyDigest',current_tenant_policy_digest,
        'taskAuthorityDigest',current_task_digest,
        'coreDecision',current_core_decision,
        'tenantDecision',current_tenant_decision,
        'extensionRequirement',current_extension_requirement,
        'taskDecision',current_task_decision
    ));
    expected_policy_input_digest := 'sha256:' || encode(digest(convert_to(
        public.company_extension_canonical_json(expected_policy_input),
        'UTF8'),'sha256'),'hex');
    IF NEW.policy_input IS DISTINCT FROM expected_policy_input
       OR NEW.policy_input_digest IS DISTINCT FROM expected_policy_input_digest
       OR NEW.tenant_policy_state_version IS DISTINCT FROM current_tenant_state_version
       OR NEW.tenant_policy_digest IS DISTINCT FROM current_tenant_policy_digest
       OR NEW.task_authority_digest IS DISTINCT FROM current_task_digest
       OR NEW.task_authority_state IS DISTINCT FROM current_task_state
       OR NEW.task_authority_requires_human IS DISTINCT FROM current_task_requires_human
       OR NEW.task_authority_updated_at IS DISTINCT FROM current_task_updated_at
       OR NEW.core_decision IS DISTINCT FROM current_core_decision
       OR NEW.tenant_decision IS DISTINCT FROM current_tenant_decision
       OR NEW.extension_requirement IS DISTINCT FROM current_extension_requirement
       OR NEW.task_decision IS DISTINCT FROM current_task_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge input is not authoritative';
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_issue_extension_effect_policy_authorization(
    p_company_id UUID,
    p_challenge_id UUID,
    p_policy_advice JSONB,
    p_policy_advice_digest TEXT,
    p_policy_result JSONB,
    p_policy_result_digest TEXT,
    p_human_decision TEXT,
    p_human_approval_id UUID,
    p_expires_at TIMESTAMPTZ
) RETURNS TABLE(authorization_id UUID,expires_at TIMESTAMPTZ)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge public.company_extension_effect_policy_challenges%ROWTYPE;
    existing public.company_extension_effect_policy_authorizations%ROWTYPE;
    issued_at TIMESTAMPTZ := clock_timestamp();
    expected_result JSONB;
    expected_result_digest TEXT;
    approval public.company_extension_effect_human_approvals%ROWTYPE;
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_core_decision TEXT;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy authorization requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF jsonb_typeof(p_policy_advice)<>'array'
       OR jsonb_typeof(p_policy_result)<>'object'
       OR p_human_decision NOT IN ('not_required','approved') THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy authorization input is malformed';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(
        p_company_id::TEXT || chr(31) || p_challenge_id::TEXT, 0
    ));
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.company_id=p_company_id
       AND challenge_row.challenge_id=p_challenge_id
       AND challenge_row.policy_advice=p_policy_advice
       AND challenge_row.policy_advice_digest=p_policy_advice_digest
       AND challenge_row.consumed_at IS NULL
       AND challenge_row.invalidated_at IS NULL
       AND challenge_row.expires_at>issued_at
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge is missing, expired, consumed, or mismatched';
    END IF;
    IF NOT public.company_extension_effect_authority_valid(
        challenge.company_id,challenge.authority_token_id,challenge.extension_row_id,
        challenge.principal_id,challenge.task_id,challenge.run_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authority changed before final authorization';
    END IF;
    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,
           current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=challenge.company_id
       AND policy.capability=challenge.capability AND policy.effect=challenge.effect
     FOR SHARE;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}',
                         'policy_controlled')
               WHEN 'always' THEN 'require_human_approval'
               WHEN 'never' THEN 'allow'
               WHEN 'policy_controlled' THEN 'allow'
               ELSE 'deny' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=challenge.extension_row_id
       AND extension.company_id=challenge.company_id
       AND extension.status='trusted'
     FOR SHARE;
    IF challenge.task_id IS NULL THEN
        current_task_decision := 'allow';
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny' END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
         FOR SHARE;
        IF NOT FOUND THEN current_task_decision := 'deny'; END IF;
    END IF;
    current_core_decision := CASE challenge.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'external_mutation' THEN 'require_human_approval'
        WHEN 'communication_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    IF current_tenant_decision IS DISTINCT FROM challenge.tenant_decision
       OR current_tenant_state_version IS DISTINCT FROM challenge.tenant_policy_state_version
       OR current_tenant_policy_digest IS DISTINCT FROM challenge.tenant_policy_digest
       OR current_extension_requirement IS DISTINCT FROM challenge.extension_requirement
       OR current_task_decision IS DISTINCT FROM challenge.task_decision
       OR current_task_state IS DISTINCT FROM challenge.task_authority_state
       OR current_task_requires_human IS DISTINCT FROM challenge.task_authority_requires_human
       OR current_task_updated_at IS DISTINCT FROM challenge.task_authority_updated_at
       OR current_core_decision IS DISTINCT FROM challenge.core_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authoritative policy changed after challenge';
    END IF;
    IF p_human_approval_id IS NOT NULL THEN
        SELECT approval_row.* INTO approval
          FROM public.company_extension_effect_human_approvals approval_row
         WHERE approval_row.approval_id=p_human_approval_id
           AND approval_row.company_id=p_company_id
           AND approval_row.challenge_id=p_challenge_id
           AND approval_row.operation_id=challenge.operation_id
           AND approval_row.effect_principal_id=challenge.principal_id
           AND approval_row.policy_input_digest=challenge.policy_input_digest
           AND approval_row.policy_advice_digest=challenge.policy_advice_digest
           AND approval_row.consumed_at IS NULL
         FOR UPDATE;
        IF NOT FOUND OR approval.decision<>'approved' OR p_human_decision<>'approved' THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect final authorization approval is invalid';
        END IF;
    ELSIF p_human_decision<>'not_required' THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization human decision is invalid';
    END IF;
    IF (
        challenge.core_decision='require_human_approval'
        OR challenge.tenant_decision='require_human_approval'
        OR challenge.extension_requirement='require_human_approval'
        OR challenge.task_decision='require_human_approval'
        OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                    WHERE advice->>'decision'='require_human_approval')
    ) AND p_human_approval_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization requires exact human approval';
    END IF;
    expected_result := public.company_extension_effect_compose_policy_result(
        p_company_id,p_challenge_id,p_human_decision
    );
    expected_result_digest := 'sha256:' || encode(digest(convert_to(
        public.company_extension_canonical_json(expected_result),'UTF8'
    ),'sha256'),'hex');
    IF expected_result->>'decision'<>'allow'
       OR p_policy_result IS DISTINCT FROM expected_result
       OR p_policy_result_digest IS DISTINCT FROM expected_result_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization result is not authoritative';
    END IF;
    SELECT authorization_row.* INTO existing
      FROM public.company_extension_effect_policy_authorizations authorization_row
     WHERE authorization_row.company_id=p_company_id
       AND authorization_row.operation_id=challenge.operation_id
       AND authorization_row.consumed_at IS NULL
       AND authorization_row.invalidated_at IS NULL
     ORDER BY authorization_row.created_at DESC
     LIMIT 1
     FOR UPDATE;
    IF FOUND AND existing.expires_at>issued_at THEN
        IF existing.challenge_id IS DISTINCT FROM p_challenge_id
           OR existing.policy_advice_digest IS DISTINCT FROM p_policy_advice_digest
           OR existing.policy_result_digest IS DISTINCT FROM p_policy_result_digest
           OR existing.human_approval_id IS DISTINCT FROM p_human_approval_id THEN
            RAISE EXCEPTION USING ERRCODE='23505',
                MESSAGE='operation already has a different live final policy authorization';
        END IF;
        RETURN QUERY SELECT existing.authorization_id,existing.expires_at;
        RETURN;
    ELSIF FOUND THEN
        UPDATE public.company_extension_effect_policy_authorizations
           SET invalidated_at=issued_at,
               invalidation_reason='expired_before_consumption'
         WHERE company_extension_effect_policy_authorizations.authorization_id=
               existing.authorization_id
           AND consumed_at IS NULL AND invalidated_at IS NULL;
    END IF;
    RETURN QUERY
    INSERT INTO public.company_extension_effect_policy_authorizations(
        company_id,challenge_id,authority_token_id,extension_row_id,principal_id,
        task_id,run_id,invocation_id,operation_id,extension_id,extension_version,
        capability,effect,resource_scope,idempotency_key,input_digest,prepared_effect,
        effect_envelope,policy_input_digest,tenant_policy_state_version,
        tenant_policy_digest,task_authority_digest,task_authority_state,
        task_authority_requires_human,task_authority_updated_at,policy_advice,
        policy_advice_digest,policy_result,policy_result_digest,human_decision,
        human_approval_id,decision,expires_at
    ) VALUES (
        challenge.company_id,challenge.challenge_id,challenge.authority_token_id,
        challenge.extension_row_id,challenge.principal_id,challenge.task_id,
        challenge.run_id,challenge.invocation_id,challenge.operation_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope,challenge.idempotency_key,
        challenge.input_digest,challenge.prepared_effect,challenge.effect_envelope,
        challenge.policy_input_digest,challenge.tenant_policy_state_version,
        challenge.tenant_policy_digest,challenge.task_authority_digest,
        challenge.task_authority_state,challenge.task_authority_requires_human,
        challenge.task_authority_updated_at,p_policy_advice,p_policy_advice_digest,
        p_policy_result,p_policy_result_digest,p_human_decision,p_human_approval_id,
        'allow',LEAST(p_expires_at,challenge.expires_at,issued_at+interval '2 minutes')
    ) RETURNING
        company_extension_effect_policy_authorizations.authorization_id,
        company_extension_effect_policy_authorizations.expires_at;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_prepare_extension_effect(
    p_operation JSONB,
    p_effect_envelope JSONB
) RETURNS TABLE(
    prepared_at TIMESTAMPTZ,
    committed_at TIMESTAMPTZ,
    terminal_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    operation_company_id UUID := (p_operation->>'companyId')::UUID;
    operation_authorization_id UUID := (p_operation->>'policyAuthorizationId')::UUID;
    operation_challenge_id UUID;
    policy_authorization RECORD;
    challenge RECORD;
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_core_decision TEXT;
    consumed_at TIMESTAMPTZ;
    prepared_row public.company_extension_effect_operations%ROWTYPE;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect prepare requires the Company OS host runtime';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM operation_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect prepare requires exact host tenant context';
    END IF;
    SELECT authorization_row.* INTO policy_authorization
      FROM public.company_extension_effect_policy_authorizations authorization_row
     WHERE authorization_row.authorization_id=operation_authorization_id
       AND authorization_row.company_id=operation_company_id
       AND authorization_row.authority_token_id=(p_operation->>'authorityTokenId')::UUID
       AND authorization_row.extension_row_id=(p_operation->>'extensionRowId')::UUID
       AND authorization_row.principal_id=(p_operation->>'principalId')::UUID
       AND authorization_row.task_id IS NOT DISTINCT FROM NULLIF(p_operation->>'taskId','')::UUID
       AND authorization_row.run_id IS NOT DISTINCT FROM NULLIF(p_operation->>'runId','')::UUID
       AND authorization_row.invocation_id=(p_operation->>'invocationId')::UUID
       AND authorization_row.operation_id=(p_operation->>'operationId')::UUID
       AND authorization_row.extension_id=p_operation->>'extensionId'
       AND authorization_row.extension_version=p_operation->>'extensionVersion'
       AND authorization_row.capability=p_operation->>'capability'
       AND authorization_row.effect=p_operation->>'effect'
       AND authorization_row.resource_scope=p_operation->'resource'
       AND authorization_row.idempotency_key=p_operation->>'idempotencyKey'
       AND authorization_row.input_digest=p_operation->>'inputDigest'
       AND authorization_row.prepared_effect=p_operation->'preparedEffect'
       AND authorization_row.effect_envelope=p_effect_envelope
       AND authorization_row.decision='allow'
       AND authorization_row.consumed_at IS NULL
       AND authorization_row.invalidated_at IS NULL
       AND authorization_row.expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final policy authorization is missing, expired, consumed, or mismatched';
    END IF;
    operation_challenge_id := policy_authorization.challenge_id;
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.challenge_id=policy_authorization.challenge_id
       AND challenge_row.company_id=policy_authorization.company_id
       AND challenge_row.policy_input_digest=policy_authorization.policy_input_digest
       AND challenge_row.policy_advice_digest=policy_authorization.policy_advice_digest
       AND challenge_row.consumed_at IS NULL
       AND challenge_row.invalidated_at IS NULL
       AND challenge_row.expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge is missing, expired, consumed, or mismatched';
    END IF;
    IF NOT public.company_extension_effect_authority_valid(
        challenge.company_id,challenge.authority_token_id,challenge.extension_row_id,
        challenge.principal_id,challenge.task_id,challenge.run_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authority changed after policy challenge';
    END IF;
    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=challenge.company_id
       AND policy.capability=challenge.capability AND policy.effect=challenge.effect
     FOR SHARE;
    IF NOT FOUND
       OR current_tenant_decision IS DISTINCT FROM challenge.tenant_decision
       OR current_tenant_state_version IS DISTINCT FROM challenge.tenant_policy_state_version
       OR current_tenant_policy_digest IS DISTINCT FROM challenge.tenant_policy_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect tenant policy changed after challenge';
    END IF;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}','policy_controlled')
               WHEN 'always' THEN 'require_human_approval' ELSE 'allow' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=challenge.extension_row_id AND extension.company_id=challenge.company_id
     FOR SHARE;
    IF challenge.task_id IS NULL THEN
        current_task_decision := 'allow';
        current_task_state := NULL;
        current_task_requires_human := NULL;
        current_task_updated_at := NULL;
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny'
               END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
         FOR SHARE;
        IF NOT FOUND THEN current_task_decision := 'deny'; END IF;
    END IF;
    /* legacy CASE retained in the challenge projection contract above */
    /*
    current_task_decision := CASE
        WHEN challenge.task_id IS NULL THEN 'allow'
        WHEN EXISTS (SELECT 1 FROM public.tasks task
                      WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
                        AND task.state IN ('open','in_progress') AND task.requires_human)
            THEN 'require_human_approval'
        WHEN EXISTS (SELECT 1 FROM public.tasks task
                      WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
                        AND task.state IN ('open','in_progress') AND NOT task.requires_human)
            THEN 'allow'
        ELSE 'deny' END;
    */
    current_core_decision := CASE challenge.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'external_mutation' THEN 'require_human_approval'
        WHEN 'communication_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    IF current_extension_requirement IS DISTINCT FROM challenge.extension_requirement
       OR current_task_decision IS DISTINCT FROM challenge.task_decision
       OR current_task_state IS DISTINCT FROM challenge.task_authority_state
       OR current_task_requires_human IS DISTINCT FROM challenge.task_authority_requires_human
       OR current_task_updated_at IS DISTINCT FROM challenge.task_authority_updated_at
       OR current_core_decision IS DISTINCT FROM challenge.core_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authoritative policy changed after challenge';
    END IF;

    IF current_core_decision='deny'
       OR current_tenant_decision='deny'
       OR current_extension_requirement='deny'
       OR current_task_decision='deny'
       OR EXISTS (SELECT 1 FROM jsonb_array_elements(policy_authorization.policy_advice) advice
                   WHERE advice->>'decision'='deny') THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy denied execution';
    END IF;
    IF policy_authorization.policy_advice IS DISTINCT FROM challenge.policy_advice
       OR policy_authorization.policy_result->>'schema'<>'hsm.extension.policy_result.v1'
       OR policy_authorization.policy_result->>'decision'<>'allow'
       OR policy_authorization.policy_result->>'humanDecision'<>policy_authorization.human_decision
       OR policy_authorization.policy_result->>'inputDigest'<>policy_authorization.policy_input_digest
       OR policy_authorization.policy_result->>'adviceDigest'<>policy_authorization.policy_advice_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final policy result or advice is not exact';
    END IF;
    IF (current_core_decision='require_human_approval'
        OR current_tenant_decision='require_human_approval'
        OR current_extension_requirement='require_human_approval'
        OR current_task_decision='require_human_approval'
        OR EXISTS (SELECT 1 FROM jsonb_array_elements(policy_authorization.policy_advice) advice
                    WHERE advice->>'decision'='require_human_approval'))
       AND (policy_authorization.human_decision<>'approved'
            OR policy_authorization.human_approval_id IS NULL) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect requires exact approved human evidence';
    END IF;
    IF policy_authorization.human_approval_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
          FROM public.company_extension_effect_human_approvals approval_row
          JOIN public.company_webauthn_ceremonies ceremony
            ON ceremony.id=approval_row.webauthn_ceremony_id
           AND ceremony.company_id=approval_row.company_id
          JOIN public.company_webauthn_credentials credential
            ON credential.company_id=ceremony.company_id
           AND credential.principal=ceremony.principal
           AND credential.credential_id=approval_row.webauthn_credential_id
          JOIN public.company_signing_keys signing_key
            ON signing_key.id=credential.signing_key_id
           AND signing_key.company_id=credential.company_id
         WHERE approval_row.approval_id=policy_authorization.human_approval_id
           AND approval_row.company_id=policy_authorization.company_id
           AND approval_row.challenge_id=policy_authorization.challenge_id
           AND approval_row.operation_id=policy_authorization.operation_id
           AND approval_row.effect_principal_id=policy_authorization.principal_id
           AND approval_row.policy_input_digest=policy_authorization.policy_input_digest
           AND approval_row.policy_advice_digest=policy_authorization.policy_advice_digest
           AND approval_row.decision='approved' AND approval_row.consumed_at IS NULL
           AND ceremony.kind='authentication'
           AND ceremony.principal=approval_row.principal
           AND ceremony.payload_digest=approval_row.webauthn_payload_digest
           AND ceremony.consumed_at IS NOT NULL
           AND ceremony.consumed_at<=ceremony.expires_at
           AND credential.counter=approval_row.webauthn_counter
           AND signing_key.key_id=approval_row.webauthn_key_id
           AND signing_key.principal_kind='human'
           AND signing_key.algorithm='es256'
           AND signing_key.verification_scheme='webauthn'
           AND signing_key.status='active' AND NOT signing_key.compromised
           AND signing_key.not_before<=clock_timestamp()
           AND (signing_key.expires_at IS NULL
                OR signing_key.expires_at>clock_timestamp())
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect approval evidence is stale, revoked, or mismatched';
    END IF;
    consumed_at := clock_timestamp();
    IF NOT public.company_consume_extension_effect_policy_authorization(
        policy_authorization.authorization_id,consumed_at
    ) THEN
        RAISE EXCEPTION 'extension effect authorization consume raced';
    END IF;
    IF NOT public.company_consume_extension_effect_policy_challenge(
        challenge.challenge_id,consumed_at
    ) THEN
        RAISE EXCEPTION 'extension effect challenge consume raced';
    END IF;
    IF policy_authorization.human_approval_id IS NOT NULL THEN
        IF NOT public.company_consume_extension_effect_human_approval(
            policy_authorization.human_approval_id,consumed_at
        ) THEN
            RAISE EXCEPTION 'extension effect approval consume raced';
        END IF;
    END IF;
    INSERT INTO public.company_extension_effect_operations (
            operation_id,company_id,extension_row_id,extension_id,extension_version,
            principal_id,task_id,run_id,invocation_id,capability,effect,resource_scope,
            idempotency_key,input_digest,policy_input_digest,policy_advice_digest,
            policy_result_digest,effective_policy_decision,authority_token_id,
            policy_challenge_id,policy_authorization_id,state,
            state_version,prepared_effect,verification,failure,latest_receipt_id,
            prepared_at,updated_at
        ) VALUES (
            (p_operation->>'operationId')::UUID,operation_company_id,
            (p_operation->>'extensionRowId')::UUID,p_operation->>'extensionId',
            p_operation->>'extensionVersion',(p_operation->>'principalId')::UUID,
            NULLIF(p_operation->>'taskId','')::UUID,
            NULLIF(p_operation->>'runId','')::UUID,
            (p_operation->>'invocationId')::UUID,p_operation->>'capability',
            p_operation->>'effect',p_operation->'resource',
            p_operation->>'idempotencyKey',p_operation->>'inputDigest',
            policy_authorization.policy_input_digest,policy_authorization.policy_advice_digest,
            policy_authorization.policy_result_digest,policy_authorization.decision,
            (p_operation->>'authorityTokenId')::UUID,operation_challenge_id,
            policy_authorization.authorization_id,'prepared',1,
            p_operation->'preparedEffect','{}'::JSONB,'{}'::JSONB,
            (p_operation->>'receiptId')::UUID,
            (p_operation->>'occurredAt')::TIMESTAMPTZ,
            (p_operation->>'occurredAt')::TIMESTAMPTZ
        )
        RETURNING * INTO prepared_row;
    INSERT INTO public.company_extension_effect_events (
            company_id,operation_id,sequence,state,effect_envelope,receipt_id,created_at
        ) VALUES (
            operation_company_id,(p_operation->>'operationId')::UUID,1,'prepared',
            p_effect_envelope,(p_operation->>'receiptId')::UUID,
            (p_operation->>'occurredAt')::TIMESTAMPTZ
        );
    RETURN QUERY SELECT prepared_row.prepared_at,prepared_row.committed_at,
                        prepared_row.terminal_at,prepared_row.updated_at;
END;
$$;
