-- Realign "flywheel_choice_policy_evidence_chk" with the evidence the recording
-- function actually builds.
--
-- WHAT WAS BROKEN. Migration 20260812020000 added "runForkSpendEvidenceDigest"
-- to the object that company_record_flywheel_choice_class_policy writes, but
-- left this CHECK -- authored 2026-07-29 -- expecting the previous 15-key
-- shape. The constraint compares "evidence" for *exact* equality against a
-- rebuilt object, so one extra key makes it unsatisfiable. Since 2026-08-12
-- every choice-class policy insert has failed with
-- 'violates check constraint "flywheel_choice_policy_evidence_chk"'.
--
-- It stayed hidden because choice_classes::db_error collapsed the SQLSTATE into
-- a generic "choice-class policy request refused", making a schema drift
-- indistinguishable from a policy decision.
--
-- The definition below is the live constraint with only the missing key added.

ALTER TABLE public.company_flywheel_choice_class_policies
    DROP CONSTRAINT flywheel_choice_policy_evidence_chk;

ALTER TABLE public.company_flywheel_choice_class_policies
    ADD CONSTRAINT flywheel_choice_policy_evidence_chk CHECK (((jsonb_typeof(evidence) = 'object'::text) AND (btrim(COALESCE((evidence ->> 'heldOutEvaluationRef'::text), ''::text)) <> ''::text) AND (btrim(COALESCE((evidence ->> 'identityResetRef'::text), ''::text)) <> ''::text) AND (btrim(COALESCE((evidence ->> 'budgetBoundaryRef'::text), ''::text)) <> ''::text) AND (btrim(COALESCE((evidence ->> 'safetyRef'::text), ''::text)) <> ''::text) AND (btrim(COALESCE((evidence ->> 'rollbackRef'::text), ''::text)) <> ''::text) AND (evidence = jsonb_build_object('schema', 'hsm.flywheel.choice-class-evidence.v1', 'choiceClass', choice_class, 'policyVersion', policy_version, 'contractHash', contract_hash, 'heldOutEvaluationRef', (evidence ->> 'heldOutEvaluationRef'::text), 'identityResetRef', (evidence ->> 'identityResetRef'::text), 'budgetBoundaryRef', (evidence ->> 'budgetBoundaryRef'::text), 'safetyRef', (evidence ->> 'safetyRef'::text), 'rollbackRef', (evidence ->> 'rollbackRef'::text), 'runForkId', to_jsonb(run_fork_id), 'runForkGateReceiptId', to_jsonb((evidence -> 'runForkGateReceiptId'::text)), 'runForkEvidenceDigest', to_jsonb((evidence -> 'runForkEvidenceDigest'::text)), 'runForkSpendEvidenceDigest', to_jsonb((evidence -> 'runForkSpendEvidenceDigest'::text)), 'tenantPooling', false, 'censoringExplicit', true, 'rewardVersioned', true)) AND (evidence_digest ~ '^[0-9a-f]{64}$'::text) AND (evidence_digest = encode(sha256(convert_to((evidence)::text, 'UTF8'::name)), 'hex'::text))));
