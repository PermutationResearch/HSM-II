-- Bind learned autonomy and trace-to-skill promotion to attributable evidence.

ALTER TABLE public.hitl_preferences
    ADD COLUMN decision_shape_hash TEXT NOT NULL DEFAULT 'legacy-unbound',
    ADD COLUMN decision_shape JSONB NOT NULL DEFAULT '{"version":"legacy-unbound.v0"}'::JSONB,
    ADD COLUMN risk_band TEXT NOT NULL DEFAULT 'unbound',
    ADD COLUMN policy_version TEXT NOT NULL DEFAULT 'unbound',
    ADD COLUMN shape_bound BOOLEAN NOT NULL DEFAULT FALSE;

ALTER TABLE public.hitl_preferences
    DROP CONSTRAINT IF EXISTS hitl_preferences_company_id_user_ref_action_kind_key;

ALTER TABLE public.hitl_preferences
    ADD CONSTRAINT hitl_preferences_decision_shape_hash_chk CHECK (
        decision_shape_hash = 'legacy-unbound'
        OR decision_shape_hash ~ '^[0-9a-f]{64}$'
    ),
    ADD CONSTRAINT hitl_preferences_decision_shape_object_chk CHECK (
        jsonb_typeof(decision_shape) = 'object'
    ),
    ADD CONSTRAINT hitl_preferences_shape_binding_chk CHECK (
        (shape_bound AND decision_shape_hash <> 'legacy-unbound'
                     AND risk_band IN ('low','medium','high','critical')
                     AND policy_version <> 'unbound')
        OR
        (NOT shape_bound AND decision_shape_hash = 'legacy-unbound'
                         AND risk_band = 'unbound'
                         AND policy_version = 'unbound')
    ),
    ADD CONSTRAINT hitl_preferences_shape_identity_key UNIQUE
        (company_id, user_ref, action_kind, decision_shape_hash);

ALTER TABLE public.hitl_override_events
    ADD COLUMN risk_score DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    ADD COLUMN risk_band TEXT NOT NULL DEFAULT 'unbound',
    ADD COLUMN decision_shape_hash TEXT NOT NULL DEFAULT 'legacy-unbound',
    ADD COLUMN decision_shape JSONB NOT NULL DEFAULT '{"version":"legacy-unbound.v0"}'::JSONB,
    ADD COLUMN shape_bound BOOLEAN NOT NULL DEFAULT FALSE,
    ADD CONSTRAINT hitl_override_events_risk_score_chk CHECK (risk_score BETWEEN 0.0 AND 1.0),
    ADD CONSTRAINT hitl_override_events_risk_band_chk CHECK (
        risk_band IN ('unbound','low','medium','high','critical')
    ),
    ADD CONSTRAINT hitl_override_events_decision_shape_hash_chk CHECK (
        decision_shape_hash = 'legacy-unbound'
        OR decision_shape_hash ~ '^[0-9a-f]{64}$'
    ),
    ADD CONSTRAINT hitl_override_events_decision_shape_object_chk CHECK (
        jsonb_typeof(decision_shape) = 'object'
    );

CREATE INDEX hitl_override_events_shape_learning_idx
    ON public.hitl_override_events
       (company_id, user_ref, action_kind, decision_shape_hash, created_at DESC);

COMMENT ON COLUMN public.hitl_preferences.decision_shape_hash IS
    'SHA-256 over the canonical hsm.hitl-decision-shape.v1 JSON. Autonomy applies only to this exact shape; legacy-unbound rows never authorize auto proceed.';
COMMENT ON COLUMN public.hitl_override_events.decision_shape IS
    'Server-normalized, bounded decision shape that the human override trained against.';

-- Old immutable event rows do not contain the new fields. Normalization is the
-- explicit upcast boundary: both historical snapshots and live projection rows
-- become the same legacy-unbound shape before drift comparison.
CREATE OR REPLACE FUNCTION public.company_hitl_preference_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'user_ref', p_snapshot -> 'user_ref',
        'action_kind', p_snapshot -> 'action_kind',
        'decision_shape_hash', COALESCE(p_snapshot -> 'decision_shape_hash', '"legacy-unbound"'::JSONB),
        'decision_shape', COALESCE(p_snapshot -> 'decision_shape', '{"version":"legacy-unbound.v0"}'::JSONB),
        'risk_band', COALESCE(p_snapshot -> 'risk_band', '"unbound"'::JSONB),
        'policy_version', COALESCE(p_snapshot -> 'policy_version', '"unbound"'::JSONB),
        'shape_bound', COALESCE(p_snapshot -> 'shape_bound', 'false'::JSONB),
        'mode', p_snapshot -> 'mode',
        'risk_threshold', p_snapshot -> 'risk_threshold',
        'override_count', p_snapshot -> 'override_count',
        'last_override_direction', p_snapshot -> 'last_override_direction',
        'confidence', p_snapshot -> 'confidence',
        'created_at', p_snapshot -> 'created_at',
        'updated_at', p_snapshot -> 'updated_at'
    )
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    WITH normalized AS (
        SELECT public.company_hitl_preference_snapshot_normalize(p_snapshot) AS snapshot
    )
    SELECT jsonb_typeof(snapshot) = 'object'
       AND snapshot ?& ARRAY[
           'id', 'company_id', 'user_ref', 'action_kind',
           'decision_shape_hash', 'decision_shape', 'risk_band', 'policy_version', 'shape_bound',
           'mode', 'risk_threshold', 'override_count', 'last_override_direction',
           'confidence', 'created_at', 'updated_at'
       ]
       AND jsonb_typeof(snapshot -> 'id') = 'string'
       AND jsonb_typeof(snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(snapshot -> 'user_ref') = 'string'
       AND jsonb_typeof(snapshot -> 'action_kind') = 'string'
       AND jsonb_typeof(snapshot -> 'decision_shape_hash') = 'string'
       AND jsonb_typeof(snapshot -> 'decision_shape') = 'object'
       AND jsonb_typeof(snapshot -> 'risk_band') = 'string'
       AND jsonb_typeof(snapshot -> 'policy_version') = 'string'
       AND jsonb_typeof(snapshot -> 'shape_bound') = 'boolean'
       AND jsonb_typeof(snapshot -> 'mode') = 'string'
       AND jsonb_typeof(snapshot -> 'risk_threshold') = 'number'
       AND jsonb_typeof(snapshot -> 'override_count') = 'number'
       AND COALESCE(jsonb_typeof(snapshot -> 'last_override_direction') IN ('string', 'null'), FALSE)
       AND jsonb_typeof(snapshot -> 'confidence') = 'number'
       AND jsonb_typeof(snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(snapshot -> 'updated_at') = 'string'
      FROM normalized
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_append_transition(
    p_company_id UUID,
    p_hitl_preference_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
    normalized_previous JSONB;
    next_event_type TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN RETURN; END IF;
    normalized_from := public.company_hitl_preference_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_hitl_preference_snapshot_normalize(p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN RETURN; END IF;
    IF NOT public.company_hitl_preference_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_hitl_preference_id, 'id')
       OR (p_to_snapshot IS NOT NULL AND (
           NOT public.company_hitl_preference_snapshot_is_valid(normalized_to)
           OR NOT public.company_replay_snapshot_identity_matches(
               normalized_to, p_company_id, p_hitl_preference_id, 'id')
       )) THEN
        RAISE EXCEPTION 'HITL preference transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version,
           public.company_event_replay_payload(
               'hitl_preference', event.event_type, event.schema_version, to_jsonb(event)
           ) AS replay_payload
      INTO previous_event
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'HITL preference history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.replay_payload ->> 'event_type' = 'hitl_preference_deleted.v1' THEN
        RAISE EXCEPTION 'deleted HITL preference history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_previous := public.company_hitl_preference_snapshot_normalize(
        previous_event.replay_payload -> 'snapshot'
    );
    IF normalized_previous IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'HITL preference projection drift: event version % does not match projection',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    next_event_type := CASE WHEN p_to_snapshot IS NULL
        THEN 'hitl_preference_deleted.v1' ELSE 'hitl_preference_changed.v1' END;
    INSERT INTO public.company_hitl_preference_events(
        company_id, hitl_preference_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_hitl_preference_id, previous_event.aggregate_version + 1,
        next_event_type, 1, normalized_from,
        CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(NULLIF(current_setting('hsm.hitl_preference_event_actor', true), ''),
                 NULLIF(current_setting('hsm.event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.hitl_preference_event_reason', true), ''),
        NULLIF(current_setting('hsm.hitl_preference_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.user_ref IS DISTINCT FROM OLD.user_ref
       OR NEW.action_kind IS DISTINCT FROM OLD.action_kind
       OR NEW.decision_shape_hash IS DISTINCT FROM OLD.decision_shape_hash
       OR NEW.decision_shape IS DISTINCT FROM OLD.decision_shape
       OR NEW.risk_band IS DISTINCT FROM OLD.risk_band
       OR NEW.policy_version IS DISTINCT FROM OLD.policy_version
       OR NEW.shape_bound IS DISTINCT FROM OLD.shape_bound THEN
        RAISE EXCEPTION 'HITL preference aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_hitl_preference_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW));
    RETURN NEW;
END
$$;

-- Preserve the already-audited event walk and normalize only its returned
-- projection. This keeps every immutable v1/v2 event intact while making
-- repair/jsonb_populate_record safe for the added NOT NULL columns.
ALTER FUNCTION public.company_replay_hitl_preference(UUID, UUID)
    RENAME TO company_replay_hitl_preference_pre_decision_shape;

CREATE FUNCTION public.company_replay_hitl_preference(
    p_company_id UUID,
    p_hitl_preference_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN replay.snapshot IS NULL THEN NULL
                ELSE public.company_hitl_preference_snapshot_normalize(replay.snapshot) END,
           replay.aggregate_version,
           replay.deleted
      FROM public.company_replay_hitl_preference_pre_decision_shape(
           p_company_id, p_hitl_preference_id) AS replay
$$;

REVOKE ALL ON FUNCTION public.company_replay_hitl_preference_pre_decision_shape(UUID, UUID)
    FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_hitl_preference(UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_replay_hitl_preference(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_replay_hitl_preference(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

-- Promotion evidence is immutable input to the promoted skill contract.
ALTER TABLE public.trace_skill_promotions
    ADD COLUMN skill_content_digest TEXT,
    ADD COLUMN evidence_trace_ids UUID[] NOT NULL DEFAULT ARRAY[]::UUID[],
    ADD COLUMN evidence_task_ids UUID[] NOT NULL DEFAULT ARRAY[]::UUID[],
    ADD COLUMN evidence_task_count INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN regression_eval_run_id UUID;

UPDATE public.trace_skill_promotions
   SET skill_content_digest = encode(sha256(convert_to(proposed_body, 'UTF8')), 'hex')
 WHERE skill_content_digest IS NULL;

ALTER TABLE public.trace_skill_promotions
    ALTER COLUMN skill_content_digest SET NOT NULL,
    ADD CONSTRAINT trace_skill_promotions_content_digest_chk CHECK (
        skill_content_digest ~ '^[0-9a-f]{64}$'
    ),
    ADD CONSTRAINT trace_skill_promotions_evidence_count_chk CHECK (
        evidence_task_count >= 0
        AND evidence_task_count = cardinality(evidence_task_ids)
    );

CREATE FUNCTION public.company_trace_skill_promotion_digest_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    expected TEXT := encode(sha256(convert_to(NEW.proposed_body, 'UTF8')), 'hex');
BEGIN
    IF TG_OP = 'UPDATE'
       AND (NEW.proposed_body IS DISTINCT FROM OLD.proposed_body
            OR NEW.skill_content_digest IS DISTINCT FROM OLD.skill_content_digest) THEN
        RAISE EXCEPTION 'trace skill proposed body identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.skill_content_digest IS NULL THEN
        NEW.skill_content_digest := expected;
    ELSIF NEW.skill_content_digest IS DISTINCT FROM expected THEN
        RAISE EXCEPTION 'trace skill proposed body digest mismatch'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER trace_skill_promotions_digest_guard
BEFORE INSERT OR UPDATE OF proposed_body, skill_content_digest
ON public.trace_skill_promotions
FOR EACH ROW EXECUTE FUNCTION public.company_trace_skill_promotion_digest_guard();

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_eval_runs_company_id
    ON public.company_eval_runs(company_id, id);

ALTER TABLE public.trace_skill_promotions
    ADD CONSTRAINT trace_skill_promotions_regression_eval_company_fk
        FOREIGN KEY (company_id, regression_eval_run_id)
        REFERENCES public.company_eval_runs(company_id, id)
        ON DELETE RESTRICT;

CREATE INDEX trace_skill_promotions_matching_evidence_idx
    ON public.trace_skill_promotions
       (company_id, proposed_skill_slug, skill_content_digest, created_at DESC);

COMMENT ON COLUMN public.trace_skill_promotions.skill_content_digest IS
    'SHA-256 of proposed_body. Distinct-task trace evidence and regression evals must name this exact revision.';
COMMENT ON COLUMN public.trace_skill_promotions.regression_eval_run_id IS
    'Passed company_eval_runs evidence attributable to the exact skill slug and content digest.';
