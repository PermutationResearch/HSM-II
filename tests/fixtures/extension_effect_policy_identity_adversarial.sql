\set ON_ERROR_STOP on

BEGIN;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE state = 'prepared'
       AND policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'policy tamper probe requires one prepared operation';
    END IF;

    BEGIN
        INSERT INTO public.company_extension_effect_operations (
            operation_id,
            company_id,
            extension_row_id,
            extension_id,
            extension_version,
            principal_id,
            task_id,
            run_id,
            invocation_id,
            capability,
            effect,
            resource_scope,
            idempotency_key,
            input_digest,
            state,
            state_version,
            prepared_effect,
            verification,
            failure,
            latest_receipt_id,
            policy_input_digest,
            policy_advice_digest,
            policy_result_digest
        ) VALUES (
            gen_random_uuid(),
            source.company_id,
            source.extension_row_id,
            source.extension_id,
            source.extension_version,
            source.principal_id,
            source.task_id,
            source.run_id,
            gen_random_uuid(),
            source.capability,
            source.effect,
            source.resource_scope,
            'tamper-null-policy-' || gen_random_uuid()::text,
            source.input_digest,
            'prepared',
            1,
            source.prepared_effect,
            '{}'::jsonb,
            '{}'::jsonb,
            source.latest_receipt_id,
            NULL,
            NULL,
            NULL
        );
        RAISE EXCEPTION 'null policy identity insert unexpectedly succeeded';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'null policy identity insert unexpectedly succeeded' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%requires complete policy identity%' THEN
                RAISE EXCEPTION 'unexpected null policy identity refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: new operation with null policy identity was refused';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    replacement_digest TEXT := 'sha256:' || repeat('f', 64);
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE state = 'prepared'
       AND policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'policy tamper probe requires one prepared operation';
    END IF;
    IF replacement_digest = source.policy_input_digest THEN
        replacement_digest := 'sha256:' || repeat('e', 64);
    END IF;

    BEGIN
        UPDATE public.company_extension_effect_operations
           SET policy_input_digest = replacement_digest
         WHERE operation_id = source.operation_id;
        RAISE EXCEPTION 'stored policy digest update unexpectedly succeeded';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'stored policy digest update unexpectedly succeeded' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%identity is immutable%' THEN
                RAISE EXCEPTION 'unexpected policy digest update refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: stored policy identity was immutable';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    source_receipt public.governance_events_stored%ROWTYPE;
    mismatched_digest TEXT := 'sha256:' || repeat('d', 64);
    mismatched_receipt_id UUID := gen_random_uuid();
    mismatched_payload JSONB;
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE state = 'prepared'
       AND policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'policy tamper probe requires one prepared operation';
    END IF;
    IF mismatched_digest = source.policy_input_digest THEN
        mismatched_digest := 'sha256:' || repeat('c', 64);
    END IF;

    SELECT *
      INTO source_receipt
      FROM public.governance_events_stored
     WHERE id = source.latest_receipt_id
       AND company_id = source.company_id;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'prepared operation receipt is missing';
    END IF;

    mismatched_payload := source_receipt.payload
        || jsonb_build_object(
            'state', 'committed',
            'state_version', 2,
            'policy_input_digest', mismatched_digest
        );

    BEGIN
        INSERT INTO public.governance_events_stored (
            id,
            company_id,
            actor,
            action,
            subject_type,
            subject_id,
            payload,
            severity,
            origin
        ) VALUES (
            mismatched_receipt_id,
            source.company_id,
            'extension_host',
            'authored_extension_effect_committed',
            'company_extension_effect',
            source.operation_id::text,
            mismatched_payload,
            'info',
            'system'
        );

        UPDATE public.company_extension_effect_operations
           SET state = 'committed',
               state_version = 2,
               external_reference = 'tamper://mismatched-policy-receipt',
               committed_at = clock_timestamp(),
               updated_at = clock_timestamp(),
               latest_receipt_id = mismatched_receipt_id
         WHERE operation_id = source.operation_id;
        RAISE EXCEPTION 'mismatched policy transition receipt unexpectedly succeeded';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'mismatched policy transition receipt unexpectedly succeeded' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%requires its matching system receipt%' THEN
                RAISE EXCEPTION 'unexpected mismatched receipt refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: transition receipt with mismatched policy identity was refused';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    forged_operation_id UUID := gen_random_uuid();
    forged_receipt_id UUID := gen_random_uuid();
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE state = 'prepared'
       AND effective_policy_decision = 'allow'
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'complete policy forgery probe requires one prepared operation';
    END IF;

    INSERT INTO public.governance_events_stored (
        id,
        company_id,
        actor,
        action,
        subject_type,
        subject_id,
        payload,
        severity,
        origin
    ) VALUES (
        forged_receipt_id,
        source.company_id,
        'extension_host',
        'authored_extension_effect_prepared',
        'company_extension_effect',
        forged_operation_id::text,
        jsonb_build_object(
            'operation_id', forged_operation_id,
            'extension_id', source.extension_id,
            'extension_version', source.extension_version,
            'state', 'prepared',
            'capability', source.capability,
            'effect', source.effect,
            'state_version', 1,
            'input_digest', source.input_digest,
            'policy_input_digest', source.policy_input_digest,
            'policy_advice_digest', source.policy_advice_digest,
            'policy_result_digest', source.policy_result_digest,
            'policy_decision', 'deny'
        ),
        'info',
        'system'
    );

    BEGIN
        INSERT INTO public.company_extension_effect_operations (
            operation_id,
            company_id,
            extension_row_id,
            extension_id,
            extension_version,
            principal_id,
            task_id,
            run_id,
            invocation_id,
            capability,
            effect,
            resource_scope,
            idempotency_key,
            input_digest,
            state,
            state_version,
            prepared_effect,
            verification,
            failure,
            latest_receipt_id,
            policy_input_digest,
            policy_advice_digest,
            policy_result_digest,
            effective_policy_decision
        ) VALUES (
            forged_operation_id,
            source.company_id,
            source.extension_row_id,
            source.extension_id,
            source.extension_version,
            source.principal_id,
            source.task_id,
            source.run_id,
            gen_random_uuid(),
            source.capability,
            source.effect,
            source.resource_scope,
            'tamper-complete-deny-' || gen_random_uuid()::text,
            source.input_digest,
            'prepared',
            1,
            source.prepared_effect,
            '{}'::jsonb,
            '{}'::jsonb,
            forged_receipt_id,
            source.policy_input_digest,
            source.policy_advice_digest,
            source.policy_result_digest,
            'deny'
        );
        RAISE EXCEPTION 'complete denied policy forgery unexpectedly succeeded';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'complete denied policy forgery unexpectedly succeeded' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%requires complete policy identity%'
               AND SQLERRM NOT LIKE '%policy_identity_chk%' THEN
                RAISE EXCEPTION 'unexpected complete denied policy refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: complete forged denied policy identity was refused';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    legacy_receipt_id UUID := gen_random_uuid();
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE state = 'prepared'
       AND effective_policy_decision = 'allow'
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy transition probe requires one prepared operation';
    END IF;

    SET LOCAL session_replication_role = replica;
    UPDATE public.company_extension_effect_operations
       SET policy_input_digest = NULL,
           policy_advice_digest = NULL,
           policy_result_digest = NULL,
           effective_policy_decision = NULL
     WHERE operation_id = source.operation_id;
    SET LOCAL session_replication_role = origin;

    INSERT INTO public.governance_events_stored (
        id,
        company_id,
        actor,
        action,
        subject_type,
        subject_id,
        payload,
        severity,
        origin
    ) VALUES (
        legacy_receipt_id,
        source.company_id,
        'extension_host',
        'authored_extension_effect_committed',
        'company_extension_effect',
        source.operation_id::text,
        jsonb_build_object(
            'operation_id', source.operation_id,
            'extension_id', source.extension_id,
            'extension_version', source.extension_version,
            'state', 'committed',
            'capability', source.capability,
            'effect', source.effect,
            'state_version', 2,
            'input_digest', source.input_digest
        ),
        'info',
        'system'
    );

    BEGIN
        UPDATE public.company_extension_effect_operations
           SET state = 'committed',
               state_version = 2,
               external_reference = 'tamper://legacy-unbound-commit',
               committed_at = clock_timestamp(),
               updated_at = clock_timestamp(),
               latest_receipt_id = legacy_receipt_id
         WHERE operation_id = source.operation_id;
        RAISE EXCEPTION 'legacy unbound prepared operation committed unexpectedly';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'legacy unbound prepared operation committed unexpectedly' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%legacy unbound extension effect may only reconcile or fail%' THEN
                RAISE EXCEPTION 'unexpected legacy transition refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: legacy unbound prepared operation could not commit';
END
$probe$;

SELECT company_id AS runtime_company_id
  FROM public.company_extension_effect_operations
 WHERE policy_input_digest IS NOT NULL
 ORDER BY prepared_at DESC
 LIMIT 1
\gset

SET LOCAL ROLE hsm_company_runtime;
SELECT public.company_set_tenant_context(:'runtime_company_id'::uuid);

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
BEGIN
    SELECT *
      INTO source
      FROM public.company_extension_effect_operations
     WHERE policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'runtime-role policy tamper probe cannot see a prepared operation';
    END IF;

    BEGIN
        INSERT INTO public.company_extension_effect_operations (
            operation_id,
            company_id,
            extension_row_id,
            extension_id,
            extension_version,
            principal_id,
            task_id,
            run_id,
            invocation_id,
            capability,
            effect,
            resource_scope,
            idempotency_key,
            input_digest,
            state,
            state_version,
            prepared_effect,
            verification,
            failure,
            latest_receipt_id,
            policy_input_digest,
            policy_advice_digest,
            policy_result_digest
        ) VALUES (
            gen_random_uuid(),
            source.company_id,
            source.extension_row_id,
            source.extension_id,
            source.extension_version,
            source.principal_id,
            source.task_id,
            source.run_id,
            gen_random_uuid(),
            source.capability,
            source.effect,
            source.resource_scope,
            'runtime-tamper-null-policy-' || gen_random_uuid()::text,
            source.input_digest,
            'prepared',
            1,
            source.prepared_effect,
            '{}'::jsonb,
            '{}'::jsonb,
            source.latest_receipt_id,
            NULL,
            NULL,
            NULL
        );
        RAISE EXCEPTION 'runtime role bypassed the complete policy identity guard';
    EXCEPTION
        WHEN OTHERS THEN
            IF SQLERRM = 'runtime role bypassed the complete policy identity guard' THEN
                RAISE;
            END IF;
            IF SQLERRM NOT LIKE '%requires complete policy identity%' THEN
                RAISE EXCEPTION 'unexpected runtime-role guard refusal: %', SQLERRM;
            END IF;
    END;

    RAISE NOTICE 'PASS: runtime role could not bypass the policy identity guard';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    forged_operation_id UUID := gen_random_uuid();
    forged_receipt_id UUID := gen_random_uuid();
BEGIN
    SELECT * INTO source
      FROM public.company_extension_effect_operations
     WHERE policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'runtime forged-allow probe cannot see a prepared operation';
    END IF;

    INSERT INTO public.governance_events (
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        forged_receipt_id,source.company_id,'extension_host',
        'authored_extension_effect_prepared','company_extension_effect',
        forged_operation_id::text,
        jsonb_build_object(
            'token_id',source.authority_token_id,
            'operation_id',forged_operation_id,
            'extension_id',source.extension_id,
            'extension_version',source.extension_version,
            'state','prepared','capability',source.capability,'effect',source.effect,
            'state_version',1,'input_digest',source.input_digest,
            'policy_input_digest',source.policy_input_digest,
            'policy_advice_digest',source.policy_advice_digest,
            'policy_result_digest',source.policy_result_digest,
            'policy_decision','allow'
        ),'info','system'
    );

    BEGIN
        INSERT INTO public.company_extension_effect_operations (
            operation_id,company_id,extension_row_id,extension_id,extension_version,
            principal_id,task_id,run_id,invocation_id,capability,effect,resource_scope,
            idempotency_key,input_digest,state,state_version,prepared_effect,
            verification,failure,latest_receipt_id,policy_input_digest,
            policy_advice_digest,policy_result_digest,effective_policy_decision,
            authority_token_id
        ) VALUES (
            forged_operation_id,source.company_id,source.extension_row_id,
            source.extension_id,source.extension_version,source.principal_id,
            source.task_id,source.run_id,gen_random_uuid(),source.capability,
            source.effect,source.resource_scope,
            'runtime-forged-allow-'||gen_random_uuid()::text,source.input_digest,
            'prepared',1,source.prepared_effect,'{}'::jsonb,'{}'::jsonb,
            forged_receipt_id,source.policy_input_digest,source.policy_advice_digest,
            source.policy_result_digest,'allow',source.authority_token_id
        );
        RAISE EXCEPTION 'runtime role forged a complete allow policy operation';
    EXCEPTION WHEN OTHERS THEN
        IF SQLERRM='runtime role forged a complete allow policy operation' THEN
            RAISE;
        END IF;
        IF SQLERRM NOT LIKE '%permission denied for table company_extension_effect_operations%' THEN
            RAISE EXCEPTION 'unexpected runtime forged-allow refusal: %',SQLERRM;
        END IF;
    END;
    RAISE NOTICE 'PASS: runtime role could not forge a complete allow policy operation';
END
$probe$;

DO $probe$
DECLARE
    source public.company_extension_effect_operations%ROWTYPE;
    forged_operation_id UUID := gen_random_uuid();
    forged_receipt_id UUID := gen_random_uuid();
    forged_envelope JSONB;
BEGIN
    SELECT * INTO source
      FROM public.company_extension_effect_operations
     WHERE policy_input_digest IS NOT NULL
     ORDER BY prepared_at DESC LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'runtime protected-function forgery probe cannot see a prepared operation';
    END IF;
    forged_envelope := jsonb_build_object(
        'schema','hsm.extension.effect.v1','extensionId',source.extension_id,
        'extensionVersion',source.extension_version,'companyId',source.company_id,
        'taskId',source.task_id,'runId',source.run_id,'invocationId',gen_random_uuid(),
        'operationId',forged_operation_id,'capability',source.capability,
        'effect',source.effect,'resource',source.resource_scope,'state','prepared',
        'idempotencyKey','runtime-protected-forgery-'||gen_random_uuid()::text,
        'inputDigest',source.input_digest,'preparedEffect',source.prepared_effect,
        'verification','{}'::jsonb,'failure','{}'::jsonb,
        'occurredAt',clock_timestamp()
    );
    INSERT INTO public.governance_events (
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        forged_receipt_id,source.company_id,'extension_host',
        'authored_extension_effect_prepared','company_extension_effect',
        forged_operation_id::text,
        jsonb_build_object(
            'token_id',source.authority_token_id,'operation_id',forged_operation_id,
            'extension_id',source.extension_id,'extension_version',source.extension_version,
            'state','prepared','capability',source.capability,'effect',source.effect,
            'state_version',1,'input_digest',source.input_digest,
            'policy_input_digest','sha256:'||repeat('a',64),
            'policy_advice_digest','sha256:'||repeat('b',64),
            'policy_result_digest','sha256:'||repeat('c',64),'policy_decision','allow'
        ),'info','system'
    );

    BEGIN
        PERFORM * FROM public.company_prepare_extension_effect(
            jsonb_build_object(
                'operationId',forged_operation_id,'companyId',source.company_id,
                'extensionRowId',source.extension_row_id,'extensionId',source.extension_id,
                'extensionVersion',source.extension_version,'principalId',source.principal_id,
                'taskId',source.task_id,'runId',source.run_id,
                'invocationId',forged_envelope->>'invocationId','capability',source.capability,
                'effect',source.effect,'resource',source.resource_scope,
                'idempotencyKey',forged_envelope->>'idempotencyKey',
                'inputDigest',source.input_digest,
                'policyAuthorizationId',gen_random_uuid(),
                'authorityTokenId',source.authority_token_id,
                'preparedEffect',source.prepared_effect,'receiptId',forged_receipt_id,
                'occurredAt',forged_envelope->>'occurredAt'
            ),
            forged_envelope
        );
        RAISE EXCEPTION 'runtime role forged allow through protected prepare function';
    EXCEPTION WHEN OTHERS THEN
        IF SQLERRM='runtime role forged allow through protected prepare function' THEN
            RAISE;
        END IF;
        IF SQLERRM NOT LIKE '%final policy authorization is missing, expired, consumed, or mismatched%' THEN
            RAISE EXCEPTION 'unexpected protected-function forged-allow refusal: %',SQLERRM;
        END IF;
    END;
    RAISE NOTICE 'PASS: runtime role could not forge allow through protected prepare function';
END
$probe$;

DO $probe$
DECLARE source public.company_extension_effect_operations%ROWTYPE;
BEGIN
    SELECT * INTO source
      FROM public.company_extension_effect_operations
     WHERE policy_authorization_id IS NOT NULL
     ORDER BY prepared_at DESC LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'runtime final-authorization probe cannot see a prepared operation';
    END IF;
    BEGIN
        INSERT INTO public.company_extension_effect_policy_authorizations(
            company_id,challenge_id,authority_token_id,extension_row_id,
            principal_id,task_id,run_id,invocation_id,operation_id,extension_id,
            extension_version,capability,effect,resource_scope,idempotency_key,
            input_digest,prepared_effect,effect_envelope,policy_input_digest,
            policy_advice,policy_advice_digest,policy_result,policy_result_digest,
            human_decision,decision,expires_at
        ) SELECT company_id,policy_challenge_id,authority_token_id,extension_row_id,
                 principal_id,task_id,run_id,gen_random_uuid(),gen_random_uuid(),
                 extension_id,extension_version,capability,effect,resource_scope,
                 'forged-final-'||gen_random_uuid()::text,input_digest,prepared_effect,
                 '{}'::jsonb,'sha256:'||repeat('a',64),'[]'::jsonb,
                 'sha256:'||repeat('b',64),'{}'::jsonb,'sha256:'||repeat('c',64),
                 'not_required','allow',clock_timestamp()+interval '1 minute'
          FROM public.company_extension_effect_operations
         WHERE operation_id=source.operation_id;
        RAISE EXCEPTION 'runtime role inserted a forged final policy authorization';
    EXCEPTION WHEN OTHERS THEN
        IF SQLERRM='runtime role inserted a forged final policy authorization' THEN RAISE; END IF;
        IF SQLERRM NOT LIKE '%permission denied for table company_extension_effect_policy_authorizations%'
           AND SQLERRM NOT LIKE '%policy authorization requires host executor%' THEN
            RAISE EXCEPTION 'unexpected final-authorization insert refusal: %',SQLERRM;
        END IF;
    END;
    BEGIN
        UPDATE public.company_extension_effect_policy_authorizations
           SET policy_result_digest='sha256:'||repeat('f',64)
         WHERE authorization_id=source.policy_authorization_id;
        RAISE EXCEPTION 'runtime role changed a final policy authorization digest';
    EXCEPTION WHEN OTHERS THEN
        IF SQLERRM='runtime role changed a final policy authorization digest' THEN RAISE; END IF;
        IF SQLERRM NOT LIKE '%permission denied for table company_extension_effect_policy_authorizations%'
           AND SQLERRM NOT LIKE '%authorization identity is immutable%' THEN
            RAISE EXCEPTION 'unexpected final-authorization update refusal: %',SQLERRM;
        END IF;
    END;
    RAISE NOTICE 'PASS: runtime role could neither forge nor amend final policy authorization';
END
$probe$;

DO $probe$
DECLARE source public.company_extension_effect_operations%ROWTYPE;
BEGIN
    SELECT * INTO source
      FROM public.company_extension_effect_operations
     WHERE policy_authorization_id IS NOT NULL
     ORDER BY prepared_at DESC LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'runtime consumption probe cannot see a prepared operation';
    END IF;
    BEGIN
        PERFORM public.company_consume_extension_effect_policy_authorization(
            source.policy_authorization_id,clock_timestamp()
        );
        RAISE EXCEPTION 'runtime role directly consumed a final authorization';
    EXCEPTION WHEN OTHERS THEN
        IF SQLERRM='runtime role directly consumed a final authorization' THEN RAISE; END IF;
        IF SQLERRM NOT LIKE '%permission denied for function company_consume_extension_effect_policy_authorization%' THEN
            RAISE EXCEPTION 'unexpected runtime direct-consume refusal: %',SQLERRM;
        END IF;
    END;
    RAISE NOTICE 'PASS: runtime role cannot burn final authority outside guarded prepare';
END
$probe$;

RESET ROLE;
ROLLBACK;
