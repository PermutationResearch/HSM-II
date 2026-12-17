-- Bind calibration evidence and policy decisions to the exact review artifact.
-- Runtime code may call the narrow outcome routine, but it cannot write the
-- calibration ledger tables directly or move an ID between artifact scopes.

ALTER TABLE company_review_policy_candidates
    ADD COLUMN IF NOT EXISTS review_artifact_id UUID,
    ADD COLUMN IF NOT EXISTS task_id UUID,
    ADD COLUMN IF NOT EXISTS run_id UUID,
    ADD COLUMN IF NOT EXISTS patch_digest TEXT;

DO $$
BEGIN
    UPDATE public.company_review_policy_candidates candidate
       SET review_artifact_id = scope.review_artifact_id,
           task_id = scope.task_id,
           run_id = scope.run_id,
           patch_digest = scope.patch_digest
      FROM (
          SELECT candidate_row.id,
                 (array_agg(outcome.review_artifact_id ORDER BY outcome.review_artifact_id))[1]
                     AS review_artifact_id,
                 (array_agg(outcome.task_id ORDER BY outcome.task_id))[1] AS task_id,
                 (array_agg(outcome.run_id ORDER BY outcome.run_id))[1] AS run_id,
                 (array_agg(outcome.patch_digest ORDER BY outcome.patch_digest))[1]
                     AS patch_digest
            FROM public.company_review_policy_candidates candidate_row
            CROSS JOIN LATERAL unnest(
                array_cat(candidate_row.support_outcome_ids,
                          candidate_row.counterexample_outcome_ids)
            ) AS ids(outcome_id)
            JOIN public.company_review_finding_outcomes outcome
              ON outcome.company_id = candidate_row.company_id
             AND outcome.id = ids.outcome_id
           GROUP BY candidate_row.id, candidate_row.company_id,
                    candidate_row.support_outcome_ids,
                    candidate_row.counterexample_outcome_ids
          HAVING count(*) = cardinality(candidate_row.support_outcome_ids)
                              + cardinality(candidate_row.counterexample_outcome_ids)
             AND count(DISTINCT outcome.review_artifact_id) = 1
             AND count(DISTINCT outcome.task_id) = 1
             AND count(DISTINCT outcome.run_id) = 1
             AND count(DISTINCT outcome.patch_digest) = 1
      ) scope
     WHERE candidate.id = scope.id;

    IF EXISTS (
        SELECT 1
          FROM public.company_review_policy_candidates
         WHERE review_artifact_id IS NULL
            OR task_id IS NULL
            OR run_id IS NULL
            OR patch_digest IS NULL
    ) THEN
        RAISE EXCEPTION
            'existing review policy candidates lack one exact artifact-bound outcome scope';
    END IF;
END $$;

-- Existing candidates were written before artifact scope was persisted. Fail
-- closed unless every one can be reconstructed from its exact outcomes,
-- annotations, publication, digest, and derived held-out decision. The old
-- routine did not persist minimum_support, so revalidation uses its minimum
-- permitted value (3); an unverifiable legacy candidate blocks the migration
-- instead of becoming promotable by trusting its stored `eligible` bit.
DO $$
DECLARE
    candidate RECORD;
    outcome_count BIGINT;
    distinct_outcome_count BIGINT;
    support_ids UUID[];
    counterexample_ids UUID[];
    refusals TEXT[];
    computed_digest TEXT;
    recall_bps BIGINT;
    metric_key TEXT;
    metric_value NUMERIC;
BEGIN
    FOR candidate IN
        SELECT * FROM public.company_review_policy_candidates
    LOOP
        SELECT count(outcome.id),count(DISTINCT outcome.id)
          INTO outcome_count,distinct_outcome_count
          FROM unnest(array_cat(candidate.support_outcome_ids,
                                candidate.counterexample_outcome_ids)) ids(outcome_id)
          LEFT JOIN public.company_review_finding_outcomes outcome
            ON outcome.company_id=candidate.company_id
           AND outcome.id=ids.outcome_id;
        IF outcome_count<>cardinality(candidate.support_outcome_ids)
                                      +cardinality(candidate.counterexample_outcome_ids)
           OR distinct_outcome_count<>outcome_count THEN
            RAISE EXCEPTION
                'legacy review candidate % does not reference a complete unique outcome set',
                candidate.id;
        END IF;

        IF EXISTS (
            SELECT 1
              FROM unnest(array_cat(candidate.support_outcome_ids,
                                    candidate.counterexample_outcome_ids)) ids(outcome_id)
             WHERE NOT EXISTS (
                 SELECT 1
                   FROM public.company_review_finding_outcomes outcome
                   JOIN public.company_os_review_annotations annotation
                     ON annotation.company_id=outcome.company_id
                    AND annotation.id=outcome.annotation_id
                    AND annotation.task_id=outcome.task_id
                    AND annotation.run_id=outcome.run_id
                    AND annotation.review_artifact_id=outcome.review_artifact_id
                   JOIN public.company_vcs_review_artifacts artifact
                     ON artifact.company_id=outcome.company_id
                    AND artifact.id=outcome.review_artifact_id
                   JOIN public.company_vcs_broker_publications publication
                     ON publication.company_id=artifact.company_id
                    AND publication.request_id=artifact.publication_request_id
                  WHERE outcome.company_id=candidate.company_id
                    AND outcome.id=ids.outcome_id
                    AND outcome.review_artifact_id=candidate.review_artifact_id
                    AND outcome.task_id=candidate.task_id
                    AND outcome.run_id=candidate.run_id
                    AND outcome.patch_digest=candidate.patch_digest
                    AND outcome.pattern_fingerprint=candidate.pattern_fingerprint
                    AND artifact.patch_digest=candidate.patch_digest
                    AND publication.task_id=candidate.task_id
                    AND publication.run_id=candidate.run_id
             )
        ) THEN
            RAISE EXCEPTION
                'legacy review candidate % lacks exact annotation or publication lineage',
                candidate.id;
        END IF;

        IF candidate.delta IS NULL
           OR jsonb_typeof(candidate.delta)<>'object'
           OR NOT candidate.delta ?& ARRAY['pattern_fingerprint','action','rationale']
           OR candidate.delta-'pattern_fingerprint'-'action'-'rationale'<>'{}'::jsonb
           OR candidate.delta->>'pattern_fingerprint' IS DISTINCT FROM candidate.pattern_fingerprint
           OR candidate.delta->>'action' NOT IN (
               'suppress_exact_pattern','require_higher_risk',
               'require_deterministic_evidence')
           OR octet_length(btrim(candidate.delta->>'rationale')) NOT BETWEEN 1 AND 4096
           OR candidate.held_out_eval IS NULL
           OR jsonb_typeof(candidate.held_out_eval)<>'object'
           OR NOT candidate.held_out_eval ?& ARRAY[
               'pack_digest','artifact_count','semantic_anchors',
               'retained_semantic_anchors','forbidden_omissions',
               'baseline_false_positives','candidate_false_positives',
               'baseline_accepted_yield','candidate_accepted_yield']
           OR candidate.held_out_eval-'pack_digest'-'artifact_count'-'semantic_anchors'
              -'retained_semantic_anchors'-'forbidden_omissions'
              -'baseline_false_positives'-'candidate_false_positives'
              -'baseline_accepted_yield'-'candidate_accepted_yield'<>'{}'::jsonb
           OR candidate.held_out_eval->>'pack_digest' IS DISTINCT FROM candidate.eval_pack_digest
           OR candidate.eval_pack_digest !~ '^[0-9a-f]{64}$' THEN
            RAISE EXCEPTION 'legacy review candidate % has an invalid policy or held-out payload',
                candidate.id;
        END IF;
        FOREACH metric_key IN ARRAY ARRAY[
            'artifact_count','semantic_anchors','retained_semantic_anchors',
            'forbidden_omissions','baseline_false_positives',
            'candidate_false_positives','baseline_accepted_yield',
            'candidate_accepted_yield'] LOOP
            IF jsonb_typeof(candidate.held_out_eval->metric_key)<>'number' THEN
                RAISE EXCEPTION 'legacy review candidate % has a nonnumeric held-out metric',
                    candidate.id;
            END IF;
            metric_value:=(candidate.held_out_eval->>metric_key)::numeric;
            IF metric_value<0 OR metric_value<>trunc(metric_value)
               OR metric_value>9223372036854775807 THEN
                RAISE EXCEPTION 'legacy review candidate % has an unbounded held-out metric',
                    candidate.id;
            END IF;
        END LOOP;

        SELECT COALESCE(array_agg(outcome.id ORDER BY outcome.id) FILTER(
                   WHERE outcome.outcome IN ('false_positive','low_value','duplicate')),
                   '{}'::uuid[]),
               COALESCE(array_agg(outcome.id ORDER BY outcome.id) FILTER(
                   WHERE outcome.outcome IN ('accepted','fixed','disputed')),
                   '{}'::uuid[])
          INTO support_ids,counterexample_ids
          FROM public.company_review_finding_outcomes outcome
         WHERE outcome.company_id=candidate.company_id
           AND outcome.id=ANY(array_cat(candidate.support_outcome_ids,
                                        candidate.counterexample_outcome_ids));
        refusals:='{}'::text[];
        IF cardinality(support_ids)<3 THEN
            refusals:=array_append(refusals,'minimum_explicit_support_not_met');
        END IF;
        IF cardinality(counterexample_ids)=0 THEN
            refusals:=array_append(refusals,'counterexample_set_missing');
        END IF;
        IF cardinality(support_ids)>0
           AND cardinality(counterexample_ids)*2>=cardinality(support_ids) THEN
            refusals:=array_append(refusals,'counterexample_conflict_too_high');
        END IF;
        IF (candidate.held_out_eval->>'artifact_count')::bigint<5
           OR (candidate.held_out_eval->>'semantic_anchors')::bigint<=0
           OR (candidate.held_out_eval->>'retained_semantic_anchors')::bigint>
              (candidate.held_out_eval->>'semantic_anchors')::bigint THEN
            RAISE EXCEPTION 'legacy review candidate % has structurally invalid held-out evidence',
                candidate.id;
        END IF;
        IF (candidate.held_out_eval->>'forbidden_omissions')::bigint>0 THEN
            refusals:=array_append(refusals,'held_out_forbidden_omission');
        END IF;
        recall_bps:=(candidate.held_out_eval->>'retained_semantic_anchors')::bigint*10000/
                    (candidate.held_out_eval->>'semantic_anchors')::bigint;
        IF recall_bps<9800 THEN
            refusals:=array_append(refusals,'held_out_semantic_anchor_recall_below_98_percent');
        END IF;
        IF (candidate.held_out_eval->>'candidate_false_positives')::bigint>
           (candidate.held_out_eval->>'baseline_false_positives')::bigint THEN
            refusals:=array_append(refusals,'held_out_false_positives_regressed');
        END IF;
        IF (candidate.held_out_eval->>'candidate_accepted_yield')::bigint<
           (candidate.held_out_eval->>'baseline_accepted_yield')::bigint THEN
            refusals:=array_append(refusals,'held_out_accepted_finding_yield_regressed');
        END IF;
        SELECT COALESCE(array_agg(reason ORDER BY reason),'{}'::text[])
          INTO refusals FROM unnest(refusals) reason;
        IF candidate.refusal_reasons IS DISTINCT FROM refusals
           OR candidate.eligible IS DISTINCT FROM (cardinality(refusals)=0) THEN
            RAISE EXCEPTION
                'legacy review candidate % has forged eligibility or refusal reasons',
                candidate.id;
        END IF;
        computed_digest:=encode(sha256(convert_to(jsonb_build_object(
            'delta',candidate.delta,'support',support_ids,
            'counterexamples',counterexample_ids,'held_out',candidate.held_out_eval
        )::text,'UTF8')),'hex');
        IF candidate.candidate_digest IS DISTINCT FROM computed_digest THEN
            RAISE EXCEPTION 'legacy review candidate % has a forged candidate digest',candidate.id;
        END IF;
    END LOOP;
END $$;

ALTER TABLE company_review_policy_candidates
    ALTER COLUMN review_artifact_id SET NOT NULL,
    ALTER COLUMN task_id SET NOT NULL,
    ALTER COLUMN run_id SET NOT NULL,
    ALTER COLUMN patch_digest SET NOT NULL;

ALTER TABLE company_review_policy_candidates
    ADD CONSTRAINT review_policy_candidate_patch_chk
        CHECK (patch_digest ~ '^[0-9a-f]{64}$'),
    ADD CONSTRAINT review_policy_candidate_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts(company_id, id) ON DELETE RESTRICT;

ALTER TABLE company_review_policy_version_events
    ADD COLUMN IF NOT EXISTS review_artifact_id UUID;

UPDATE public.company_review_policy_version_events event
   SET review_artifact_id = candidate.review_artifact_id
  FROM public.company_review_policy_candidates candidate
 WHERE event.company_id = candidate.company_id
   AND event.candidate_id = candidate.id
   AND event.review_artifact_id IS NULL;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM public.company_review_policy_version_events
         WHERE review_artifact_id IS NULL
    ) THEN
        RAISE EXCEPTION 'existing review policy events lack an artifact binding';
    END IF;
END $$;

ALTER TABLE company_review_policy_version_events
    ALTER COLUMN review_artifact_id SET NOT NULL;

ALTER TABLE company_review_policy_version_events
    ADD CONSTRAINT review_policy_event_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts(company_id, id) ON DELETE RESTRICT;

-- This is the only runtime write path for explicit outcomes. The exact
-- artifact publication, task/run, patch, and annotation are rechecked inside
-- the SECURITY DEFINER boundary before the append-only row is created.
DROP FUNCTION IF EXISTS company_review_record_finding_outcome(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,TEXT);
CREATE OR REPLACE FUNCTION company_review_record_finding_outcome(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_review_artifact_id UUID,
    p_annotation_id UUID,p_submission_key UUID,p_patch_digest TEXT,
    p_pattern_fingerprint TEXT,p_outcome TEXT,p_reason TEXT,p_evidence_refs JSONB,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    stored_patch TEXT; existing RECORD; outcome_id UUID; authenticated_principal TEXT;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'finding outcome requires an exact signed tenant context';
    END IF;
    IF p_principal_token_id IS NULL
       OR p_principal_token IS NULL
       OR length(btrim(p_principal_token)) NOT BETWEEN 16 AND 512
       OR NOT EXISTS (
           SELECT 1
             FROM public.company_authenticate_principal_token(
                 p_company_id,
                 encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'),
                 FALSE
             ) authenticated
            WHERE authenticated.token_id=p_principal_token_id
       ) THEN
        RAISE EXCEPTION 'finding outcome requires a valid bound principal bearer';
    END IF;
    IF p_patch_digest !~ '^[0-9a-f]{64}$'
       OR p_pattern_fingerprint !~ '^[0-9a-f]{64}$'
       OR p_outcome NOT IN ('accepted','fixed','false_positive','low_value','duplicate','disputed')
       OR p_reason IS NULL OR octet_length(p_reason) NOT BETWEEN 1 AND 4096
       OR p_actor IS NULL OR length(p_actor) NOT BETWEEN 1 AND 256
       OR jsonb_typeof(p_evidence_refs) <> 'array'
       OR jsonb_array_length(p_evidence_refs) NOT BETWEEN 1 AND 64
       OR EXISTS (
           SELECT 1 FROM jsonb_array_elements(p_evidence_refs) evidence
            WHERE jsonb_typeof(evidence) <> 'string'
               OR octet_length(evidence #>> '{}') NOT BETWEEN 1 AND 512
       ) THEN
        RAISE EXCEPTION 'finding outcome input is not exact and bounded';
    END IF;

    SELECT artifact.patch_digest INTO stored_patch
      FROM public.company_vcs_review_artifacts artifact
      JOIN public.company_vcs_broker_publications publication
        ON publication.company_id = artifact.company_id
       AND publication.request_id = artifact.publication_request_id
     WHERE artifact.company_id = p_company_id
       AND artifact.id = p_review_artifact_id
       AND publication.task_id = p_task_id
       AND publication.run_id = p_run_id;
    IF stored_patch IS NULL OR stored_patch IS DISTINCT FROM p_patch_digest THEN
        RAISE EXCEPTION 'finding outcome artifact is not bound to the exact task/run/patch';
    END IF;

    SELECT authenticated.principal INTO authenticated_principal
      FROM public.company_authenticate_principal_token(
          p_company_id,
          encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'),
          FALSE
      ) authenticated
     WHERE authenticated.token_id=p_principal_token_id;
    IF authenticated_principal IS NULL OR p_actor IS DISTINCT FROM authenticated_principal THEN
        RAISE EXCEPTION 'finding outcome actor must match the authenticated principal';
    END IF;
    IF NOT EXISTS (
       SELECT 1
          FROM public.company_os_review_annotations annotation
         WHERE annotation.company_id = p_company_id
           AND annotation.id = p_annotation_id
           AND annotation.task_id = p_task_id
           AND annotation.run_id = p_run_id
           AND annotation.review_artifact_id = p_review_artifact_id
    ) THEN
        RAISE EXCEPTION 'finding outcome annotation is not bound to the exact artifact';
    END IF;

    SELECT * INTO existing
      FROM public.company_review_finding_outcomes outcome
     WHERE outcome.company_id = p_company_id
       AND outcome.annotation_id = p_annotation_id
       AND outcome.submission_key = p_submission_key;
    IF existing.id IS NOT NULL THEN
        IF existing.task_id IS DISTINCT FROM p_task_id
           OR existing.run_id IS DISTINCT FROM p_run_id
           OR existing.review_artifact_id IS DISTINCT FROM p_review_artifact_id
           OR existing.patch_digest IS DISTINCT FROM p_patch_digest
           OR existing.pattern_fingerprint IS DISTINCT FROM p_pattern_fingerprint
           OR existing.outcome IS DISTINCT FROM p_outcome
           OR existing.reason IS DISTINCT FROM p_reason
           OR existing.evidence_refs IS DISTINCT FROM p_evidence_refs
           OR existing.recorded_by IS DISTINCT FROM p_actor THEN
            RAISE EXCEPTION 'finding outcome idempotency key already owns a different request';
        END IF;
        RETURN existing.id;
    END IF;

    INSERT INTO public.company_review_finding_outcomes
       (company_id,task_id,run_id,review_artifact_id,annotation_id,submission_key,
        patch_digest,pattern_fingerprint,outcome,reason,evidence_refs,recorded_by)
    VALUES(p_company_id,p_task_id,p_run_id,p_review_artifact_id,p_annotation_id,
           p_submission_key,p_patch_digest,p_pattern_fingerprint,p_outcome,p_reason,
           p_evidence_refs,p_actor)
    RETURNING id INTO outcome_id;
    RETURN outcome_id;
END $$;

DROP TRIGGER IF EXISTS trg_review_00_finding_outcome_direct_dml
    ON company_review_finding_outcomes;
CREATE TRIGGER trg_review_00_finding_outcome_direct_dml
    BEFORE INSERT ON company_review_finding_outcomes
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();

-- Replace the old company-only function signatures. Keeping them callable
-- would leave a same-company cross-artifact bypass behind the new API.
DROP FUNCTION IF EXISTS company_review_persist_policy_candidate(
    UUID,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT);
DROP FUNCTION IF EXISTS company_review_promote_policy_candidate(
    UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT);
DROP FUNCTION IF EXISTS company_review_rollback_policy_promotion(
    UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT);

CREATE OR REPLACE FUNCTION company_review_persist_policy_candidate(
    p_company_id UUID,p_review_artifact_id UUID,p_task_id UUID,p_run_id UUID,
    p_patch_digest TEXT,p_delta JSONB,p_outcome_ids UUID[],p_held_out JSONB,
    p_minimum_support INTEGER,p_expected_support UUID[],
    p_expected_counterexamples UUID[],p_expected_eligible BOOLEAN,
    p_expected_refusals TEXT[],p_principal_token_id UUID,p_principal_token TEXT,
    p_actor TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    outcome_count BIGINT; support_ids UUID[]; counterexample_ids UUID[];
    refusals TEXT[]:='{}'; computed_digest TEXT; candidate_id UUID; existing RECORD;
    recall_bps BIGINT; metric_key TEXT; metric_value NUMERIC;
BEGIN
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_vcs_review_artifacts artifact
          JOIN public.company_vcs_broker_publications publication
            ON publication.company_id = artifact.company_id
           AND publication.request_id = artifact.publication_request_id
         WHERE artifact.company_id = p_company_id
           AND artifact.id = p_review_artifact_id
           AND artifact.patch_digest = p_patch_digest
           AND publication.task_id = p_task_id
           AND publication.run_id = p_run_id
    ) THEN
        RAISE EXCEPTION 'review policy candidate artifact binding is not exact';
    END IF;
    IF cardinality(p_outcome_ids) NOT BETWEEN 1 AND 200
       OR (SELECT count(DISTINCT id) FROM unnest(p_outcome_ids) id)<>cardinality(p_outcome_ids)
       OR p_minimum_support NOT BETWEEN 3 AND 100
       OR jsonb_typeof(p_delta)<>'object'
       OR NOT p_delta ?& ARRAY['pattern_fingerprint','action','rationale']
       OR p_delta-'pattern_fingerprint'-'action'-'rationale'<>'{}'::jsonb
       OR p_delta->>'pattern_fingerprint' !~ '^[0-9a-f]{64}$'
       OR p_delta->>'action' NOT IN ('suppress_exact_pattern','require_higher_risk','require_deterministic_evidence')
       OR octet_length(btrim(p_delta->>'rationale')) NOT BETWEEN 1 AND 4096
       OR jsonb_typeof(p_held_out)<>'object'
       OR NOT p_held_out ?& ARRAY['pack_digest','artifact_count','semantic_anchors',
          'retained_semantic_anchors','forbidden_omissions','baseline_false_positives',
          'candidate_false_positives','baseline_accepted_yield','candidate_accepted_yield']
       OR p_held_out-'pack_digest'-'artifact_count'-'semantic_anchors'
          -'retained_semantic_anchors'-'forbidden_omissions'-'baseline_false_positives'
          -'candidate_false_positives'-'baseline_accepted_yield'-'candidate_accepted_yield'<>'{}'::jsonb
       OR p_held_out->>'pack_digest' !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'review policy candidate input is not exact and bounded';
    END IF;
    FOREACH metric_key IN ARRAY ARRAY['artifact_count','semantic_anchors',
        'retained_semantic_anchors','forbidden_omissions','baseline_false_positives',
        'candidate_false_positives','baseline_accepted_yield','candidate_accepted_yield'] LOOP
        IF jsonb_typeof(p_held_out->metric_key)<>'number' THEN
            RAISE EXCEPTION 'held-out review evidence requires nonnegative integer metrics';
        END IF;
        metric_value:=(p_held_out->>metric_key)::numeric;
        IF metric_value<0 OR metric_value<>trunc(metric_value)
           OR metric_value>9223372036854775807 THEN
            RAISE EXCEPTION 'held-out review evidence requires nonnegative integer metrics';
        END IF;
    END LOOP;
    SELECT count(*),
           COALESCE(array_agg(id ORDER BY id) FILTER(
             WHERE outcome IN ('false_positive','low_value','duplicate')),'{}'::uuid[]),
           COALESCE(array_agg(id ORDER BY id) FILTER(
             WHERE outcome IN ('accepted','fixed','disputed')),'{}'::uuid[])
      INTO outcome_count,support_ids,counterexample_ids
      FROM public.company_review_finding_outcomes outcome
     WHERE outcome.company_id=p_company_id AND outcome.id=ANY(p_outcome_ids)
       AND outcome.review_artifact_id=p_review_artifact_id
       AND outcome.task_id=p_task_id AND outcome.run_id=p_run_id
       AND outcome.patch_digest=p_patch_digest
       AND outcome.pattern_fingerprint=p_delta->>'pattern_fingerprint';
    IF outcome_count<>cardinality(p_outcome_ids) THEN
        RAISE EXCEPTION 'review policy candidate outcomes are missing, foreign, or incomparable';
    END IF;
    IF cardinality(support_ids)>100 OR cardinality(counterexample_ids)>100 THEN
        RAISE EXCEPTION 'review policy candidate outcome class exceeds 100';
    END IF;
    IF cardinality(support_ids)<p_minimum_support THEN
        refusals:=array_append(refusals,'minimum_explicit_support_not_met');
    END IF;
    IF cardinality(counterexample_ids)=0 THEN
        refusals:=array_append(refusals,'counterexample_set_missing');
    END IF;
    IF cardinality(support_ids)>0
       AND cardinality(counterexample_ids)*2>=cardinality(support_ids) THEN
        refusals:=array_append(refusals,'counterexample_conflict_too_high');
    END IF;
    IF (p_held_out->>'artifact_count')::bigint<5
       OR (p_held_out->>'semantic_anchors')::bigint<=0
       OR (p_held_out->>'retained_semantic_anchors')::bigint>
          (p_held_out->>'semantic_anchors')::bigint THEN
        RAISE EXCEPTION 'held-out review evidence is structurally invalid';
    END IF;
    IF (p_held_out->>'forbidden_omissions')::bigint>0 THEN
        refusals:=array_append(refusals,'held_out_forbidden_omission');
    END IF;
    recall_bps:=(p_held_out->>'retained_semantic_anchors')::bigint*10000/
               (p_held_out->>'semantic_anchors')::bigint;
    IF recall_bps<9800 THEN
        refusals:=array_append(refusals,'held_out_semantic_anchor_recall_below_98_percent');
    END IF;
    IF (p_held_out->>'candidate_false_positives')::bigint>
       (p_held_out->>'baseline_false_positives')::bigint THEN
        refusals:=array_append(refusals,'held_out_false_positives_regressed');
    END IF;
    IF (p_held_out->>'candidate_accepted_yield')::bigint<
       (p_held_out->>'baseline_accepted_yield')::bigint THEN
        refusals:=array_append(refusals,'held_out_accepted_finding_yield_regressed');
    END IF;
    SELECT COALESCE(array_agg(reason ORDER BY reason),'{}'::text[]) INTO refusals
      FROM unnest(refusals) reason;
    IF support_ids IS DISTINCT FROM p_expected_support
       OR counterexample_ids IS DISTINCT FROM p_expected_counterexamples
       OR (cardinality(refusals)=0) IS DISTINCT FROM p_expected_eligible
       OR refusals IS DISTINCT FROM p_expected_refusals THEN
        RAISE EXCEPTION 'review policy candidate does not match database-derived eligibility';
    END IF;
    computed_digest:=encode(sha256(convert_to(jsonb_build_object(
        'artifact_id',p_review_artifact_id,'task_id',p_task_id,'run_id',p_run_id,
        'patch_digest',p_patch_digest,'delta',p_delta,'support',support_ids,
        'counterexamples',counterexample_ids,'held_out',p_held_out)::text,'UTF8')),'hex');
    INSERT INTO public.company_review_policy_candidates
        (company_id,review_artifact_id,task_id,run_id,patch_digest,candidate_digest,
         pattern_fingerprint,delta,support_outcome_ids,counterexample_outcome_ids,
         held_out_eval,eval_pack_digest,eligible,refusal_reasons,created_by)
    VALUES(p_company_id,p_review_artifact_id,p_task_id,p_run_id,p_patch_digest,
           computed_digest,p_delta->>'pattern_fingerprint',p_delta,support_ids,
           counterexample_ids,p_held_out,p_held_out->>'pack_digest',
           cardinality(refusals)=0,refusals,p_actor)
    ON CONFLICT(company_id,candidate_digest) DO NOTHING RETURNING id INTO candidate_id;
    IF candidate_id IS NULL THEN
        SELECT * INTO existing FROM public.company_review_policy_candidates candidate
         WHERE candidate.company_id=p_company_id AND candidate.candidate_digest=computed_digest;
        IF existing.review_artifact_id IS DISTINCT FROM p_review_artifact_id
           OR existing.task_id IS DISTINCT FROM p_task_id
           OR existing.run_id IS DISTINCT FROM p_run_id
           OR existing.patch_digest IS DISTINCT FROM p_patch_digest
           OR existing.pattern_fingerprint IS DISTINCT FROM p_delta->>'pattern_fingerprint'
           OR existing.delta IS DISTINCT FROM p_delta
           OR existing.support_outcome_ids IS DISTINCT FROM support_ids
           OR existing.counterexample_outcome_ids IS DISTINCT FROM counterexample_ids
           OR existing.held_out_eval IS DISTINCT FROM p_held_out
           OR existing.eligible IS DISTINCT FROM (cardinality(refusals)=0)
           OR existing.refusal_reasons IS DISTINCT FROM refusals THEN
            RAISE EXCEPTION 'conflicting review policy candidate replay';
        END IF;
        candidate_id:=existing.id;
    END IF;
    RETURN candidate_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_promote_policy_candidate(
    p_company_id UUID,p_review_artifact_id UUID,p_candidate_id UUID,p_decision_key UUID,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE previous UUID; event_id UUID; next_version BIGINT;
    replay public.company_review_policy_version_events%ROWTYPE;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(p_company_id::text||':review-policy',0));
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_decision_key='00000000-0000-0000-0000-000000000000'::uuid
       OR p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096
       OR NOT EXISTS(SELECT 1 FROM public.company_review_policy_candidates candidate
                      JOIN public.company_vcs_review_artifacts artifact
                        ON artifact.company_id=candidate.company_id
                       AND artifact.id=candidate.review_artifact_id
                      JOIN public.company_vcs_broker_publications publication
                        ON publication.company_id=artifact.company_id
                       AND publication.request_id=artifact.publication_request_id
                      WHERE candidate.company_id=p_company_id AND candidate.id=p_candidate_id
                        AND candidate.review_artifact_id=p_review_artifact_id
                        AND candidate.task_id=publication.task_id
                        AND candidate.run_id=publication.run_id
                        AND candidate.patch_digest=artifact.patch_digest
                        AND candidate.eligible) THEN
        RAISE EXCEPTION 'review policy candidate is missing, unsupported, or failed held-out gates';
    END IF;
    SELECT * INTO replay FROM public.company_review_policy_version_events event
     WHERE event.company_id=p_company_id AND event.decision_key=p_decision_key;
    IF replay.id IS NOT NULL THEN
        IF replay.review_artifact_id<>p_review_artifact_id
           OR replay.decision<>'promoted' OR replay.candidate_id<>p_candidate_id
           OR replay.decided_principal_token_id<>p_principal_token_id
           OR replay.decided_by<>p_actor OR replay.reason<>p_reason
           OR replay.reverses_event_id IS NOT NULL THEN
            RAISE EXCEPTION 'review policy decision key owns a different immutable decision';
        END IF;
        RETURN replay.id;
    END IF;
    SELECT active_candidate_id INTO previous FROM public.company_review_policy_version_events
     WHERE company_id=p_company_id ORDER BY version DESC LIMIT 1;
    IF previous=p_candidate_id THEN RAISE EXCEPTION 'review policy candidate is already the active version'; END IF;
    SELECT COALESCE(max(version),0)+1 INTO next_version
      FROM public.company_review_policy_version_events WHERE company_id=p_company_id;
    INSERT INTO public.company_review_policy_version_events
       (company_id,review_artifact_id,version,decision_key,decision,candidate_id,
        previous_active_candidate_id,active_candidate_id,decided_principal_token_id,
        decided_by,reason)
    VALUES(p_company_id,p_review_artifact_id,next_version,p_decision_key,'promoted',
           p_candidate_id,previous,p_candidate_id,p_principal_token_id,p_actor,p_reason)
    RETURNING id INTO event_id;
    RETURN event_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_rollback_policy_promotion(
    p_company_id UUID,p_review_artifact_id UUID,p_promotion_event_id UUID,
    p_candidate_id UUID,p_decision_key UUID,p_principal_token_id UUID,
    p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE current_event public.company_review_policy_version_events%ROWTYPE;
    replay public.company_review_policy_version_events%ROWTYPE;
    event_id UUID; next_version BIGINT;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(p_company_id::text||':review-policy',0));
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_decision_key='00000000-0000-0000-0000-000000000000'::uuid
       OR p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096 THEN
        RAISE EXCEPTION 'review policy rollback reason is invalid';
    END IF;
    SELECT * INTO replay FROM public.company_review_policy_version_events event
     WHERE event.company_id=p_company_id AND event.decision_key=p_decision_key;
    IF replay.id IS NOT NULL THEN
        IF replay.review_artifact_id<>p_review_artifact_id
           OR replay.decision<>'rolled_back' OR replay.candidate_id<>p_candidate_id
           OR replay.reverses_event_id<>p_promotion_event_id
           OR replay.decided_principal_token_id<>p_principal_token_id
           OR replay.decided_by<>p_actor OR replay.reason<>p_reason THEN
            RAISE EXCEPTION 'review policy decision key owns a different immutable decision';
        END IF;
        RETURN replay.id;
    END IF;
    SELECT * INTO current_event FROM public.company_review_policy_version_events
     WHERE company_id=p_company_id ORDER BY version DESC LIMIT 1;
    IF current_event.id IS NULL OR current_event.id<>p_promotion_event_id
       OR current_event.review_artifact_id<>p_review_artifact_id
       OR current_event.candidate_id<>p_candidate_id
       OR current_event.decision<>'promoted' THEN
        RAISE EXCEPTION 'only the currently active review policy promotion can be rolled back';
    END IF;
    SELECT COALESCE(max(version),0)+1 INTO next_version
      FROM public.company_review_policy_version_events WHERE company_id=p_company_id;
    INSERT INTO public.company_review_policy_version_events
       (company_id,review_artifact_id,version,decision_key,decision,candidate_id,
        previous_active_candidate_id,active_candidate_id,reverses_event_id,
        decided_principal_token_id,decided_by,reason)
    VALUES(p_company_id,p_review_artifact_id,next_version,p_decision_key,'rolled_back',
           current_event.candidate_id,current_event.previous_active_candidate_id,
           current_event.previous_active_candidate_id,current_event.id,
           p_principal_token_id,p_actor,p_reason)
    RETURNING id INTO event_id;
    RETURN event_id;
END $$;

ALTER FUNCTION company_review_record_finding_outcome(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,UUID,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_persist_policy_candidate(
    UUID,UUID,UUID,UUID,TEXT,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_promote_policy_candidate(
    UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_rollback_policy_promotion(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;

GRANT SELECT,INSERT ON company_review_finding_outcomes TO hsm_review_ledger_owner;
GRANT SELECT ON company_vcs_review_artifacts,company_vcs_broker_publications
    TO hsm_review_ledger_owner;
GRANT EXECUTE ON FUNCTION app_current_company_id() TO hsm_review_ledger_owner;
GRANT EXECUTE ON FUNCTION company_authenticate_principal_token(UUID,TEXT,BOOLEAN)
    TO hsm_review_ledger_owner;
REVOKE ALL ON FUNCTION company_review_record_finding_outcome(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,UUID,TEXT,TEXT)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_persist_policy_candidate(
    UUID,UUID,UUID,UUID,TEXT,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_promote_policy_candidate(
    UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_rollback_policy_promotion(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_review_record_finding_outcome(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,UUID,TEXT,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_persist_policy_candidate(
    UUID,UUID,UUID,UUID,TEXT,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_promote_policy_candidate(
    UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_rollback_policy_promotion(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
REVOKE INSERT ON company_review_finding_outcomes FROM hsm_company_runtime;

-- Retention hides old rows from the ordinary governance_events view. Replay
-- identity must still consult the append-only store, but runtime must not gain
-- a general stored-ledger read capability just to do that lookup.
CREATE OR REPLACE FUNCTION company_review_lookup_governance_receipt(
    p_company_id UUID,p_action TEXT,p_subject_type TEXT,p_subject_id TEXT)
RETURNS TABLE(receipt_id UUID,receipt_payload JSONB)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'review receipt lookup requires an exact signed tenant context';
    END IF;
    IF p_action NOT IN (
           'review_finding_outcome_recorded',
           'review_policy_candidate_proposed',
           'review_policy_promoted',
           'review_policy_rolled_back'
       )
       OR p_subject_type IS NULL OR length(btrim(p_subject_type)) NOT BETWEEN 1 AND 128
       OR p_subject_id IS NULL OR length(btrim(p_subject_id)) NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'review receipt lookup key is not bounded';
    END IF;
    RETURN QUERY
    SELECT event.id,event.payload
      FROM public.governance_events_stored event
     WHERE event.company_id=p_company_id
       AND event.action=p_action
       AND event.subject_type=p_subject_type
       AND event.subject_id=p_subject_id
       AND event.origin='system'
     ORDER BY event.created_at,event.id
     LIMIT 1;
END $$;

ALTER FUNCTION company_review_lookup_governance_receipt(UUID,TEXT,TEXT,TEXT)
    OWNER TO hsm_company_migration_owner;
REVOKE ALL ON FUNCTION company_review_lookup_governance_receipt(UUID,TEXT,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_review_lookup_governance_receipt(UUID,TEXT,TEXT,TEXT)
    TO hsm_company_runtime;

-- Policy event receipts are keyed by the immutable event, so an HTTP retry
-- cannot append a second system receipt for the same promotion or rollback.
CREATE UNIQUE INDEX IF NOT EXISTS uq_review_policy_receipt_event
    ON public.governance_events_stored(company_id,action,subject_type,subject_id)
    WHERE origin='system'
      AND action IN ('review_policy_promoted','review_policy_rolled_back');
