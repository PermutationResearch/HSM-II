-- First-class Company OS Improvement Episodes.
--
-- An episode binds a mature decision outcome and its inert learning proposal
-- to canonical evaluation, promotion, and successor evidence. These ledgers
-- describe learning; they do not grant promotion or runtime authority.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_observed_si_cycles_company_id_id
    ON public.company_observed_si_cycles(company_id, id);

CREATE TABLE public.company_improvement_episodes (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL,
    improvement_key TEXT NOT NULL CHECK (
        improvement_key = btrim(improvement_key)
        AND char_length(improvement_key) BETWEEN 1 AND 200
    ),
    source_decision_episode_id UUID NOT NULL,
    source_outcome_observation_id UUID NOT NULL,
    source_outcome_sequence BIGINT NOT NULL CHECK (source_outcome_sequence > 0),
    source_outcome_event_hash TEXT NOT NULL CHECK (
        source_outcome_event_hash ~ '^sha256:[0-9a-f]{64}$'
    ),
    source_outcome_document JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(source_outcome_document) = 'object'),
    source_outcome_document_digest TEXT NOT NULL DEFAULT
        'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
        CHECK (source_outcome_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    learning_proposal_id UUID NOT NULL,
    source_learning_sequence BIGINT NOT NULL CHECK (source_learning_sequence > 0),
    source_learning_event_hash TEXT NOT NULL CHECK (
        source_learning_event_hash ~ '^sha256:[0-9a-f]{64}$'
    ),
    source_learning_document JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(source_learning_document) = 'object'),
    source_learning_document_digest TEXT NOT NULL DEFAULT
        'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
        CHECK (source_learning_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    evaluator_ref TEXT NOT NULL CHECK (char_length(btrim(evaluator_ref)) > 0),
    evaluator_version TEXT NOT NULL CHECK (char_length(btrim(evaluator_version)) > 0),
    evaluator_digest TEXT NOT NULL CHECK (evaluator_digest ~ '^sha256:[0-9a-f]{64}$'),
    max_trials INTEGER NOT NULL CHECK (max_trials BETWEEN 1 AND 100000),
    max_spend_microunits BIGINT NOT NULL CHECK (max_spend_microunits > 0),
    opened_by TEXT NOT NULL CHECK (char_length(btrim(opened_by)) > 0),
    opened_at TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, improvement_key),
    UNIQUE (
        company_id,
        source_decision_episode_id,
        source_outcome_observation_id,
        learning_proposal_id
    ),
    CONSTRAINT company_improvement_episode_decision_fk
        FOREIGN KEY (company_id, source_decision_episode_id)
        REFERENCES public.company_decision_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_episode_proposal_fk
        FOREIGN KEY (company_id, learning_proposal_id)
        REFERENCES public.self_improvement_proposals(company_id, id)
        ON DELETE RESTRICT,
    CHECK (source_learning_sequence > source_outcome_sequence),
    CHECK (opened_at >= (source_learning_document #>> '{body,proposed_at}')::timestamptz)
);

CREATE INDEX company_improvement_episodes_company_opened_idx
    ON public.company_improvement_episodes(company_id, opened_at DESC, id);

CREATE TABLE public.company_improvement_evaluation_bindings (
    company_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    episode_id UUID NOT NULL,
    source_eval_run_id UUID NOT NULL,
    source_document JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(source_document) = 'object'),
    source_digest TEXT NOT NULL DEFAULT
        'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
        CHECK (source_digest ~ '^sha256:[0-9a-f]{64}$'),
    bound_by TEXT NOT NULL CHECK (char_length(btrim(bound_by)) > 0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, episode_id, source_eval_run_id),
    CONSTRAINT company_improvement_evaluation_episode_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_improvement_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_evaluation_source_fk
        FOREIGN KEY (company_id, source_eval_run_id)
        REFERENCES public.si_eval_runs(company_id, id)
        ON DELETE RESTRICT
);

CREATE TABLE public.company_improvement_promotion_bindings (
    company_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    episode_id UUID NOT NULL,
    source_promotion_id UUID NOT NULL,
    promoted_skill_id UUID NOT NULL,
    source_document JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(source_document) = 'object'),
    source_digest TEXT NOT NULL DEFAULT
        'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
        CHECK (source_digest ~ '^sha256:[0-9a-f]{64}$'),
    bound_by TEXT NOT NULL CHECK (char_length(btrim(bound_by)) > 0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, episode_id, source_promotion_id),
    CONSTRAINT company_improvement_promotion_episode_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_improvement_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_promotion_source_fk
        FOREIGN KEY (company_id, source_promotion_id)
        REFERENCES public.trace_skill_promotions(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_promotion_skill_fk
        FOREIGN KEY (company_id, promoted_skill_id)
        REFERENCES public.company_skills(company_id, id)
        ON DELETE RESTRICT
);

CREATE TABLE public.company_improvement_successor_bindings (
    company_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    episode_id UUID NOT NULL,
    source_cycle_id UUID NOT NULL,
    promoted_skill_id UUID NOT NULL,
    exposure_run_id UUID NOT NULL,
    outcome_apply_id UUID NOT NULL,
    source_document JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(source_document) = 'object'),
    source_digest TEXT NOT NULL DEFAULT
        'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
        CHECK (source_digest ~ '^sha256:[0-9a-f]{64}$'),
    bound_by TEXT NOT NULL CHECK (char_length(btrim(bound_by)) > 0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, episode_id),
    UNIQUE (company_id, source_cycle_id),
    CONSTRAINT company_improvement_successor_episode_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_improvement_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_successor_source_fk
        FOREIGN KEY (company_id, source_cycle_id)
        REFERENCES public.company_observed_si_cycles(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_successor_skill_fk
        FOREIGN KEY (company_id, promoted_skill_id)
        REFERENCES public.company_skills(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_successor_run_fk
        FOREIGN KEY (company_id, exposure_run_id)
        REFERENCES public.agent_runs_stored(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_improvement_successor_apply_fk
        FOREIGN KEY (company_id, outcome_apply_id)
        REFERENCES public.self_improvement_applies(company_id, id)
        ON DELETE RESTRICT
);

CREATE OR REPLACE FUNCTION public.company_improvement_episode_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    outcome_sequence BIGINT;
    outcome_hash TEXT;
    outcome_document JSONB;
    learning_sequence BIGINT;
    learning_hash TEXT;
    learning_document JSONB;
BEGIN
    SELECT sequence, event_hash, event_document
      INTO outcome_sequence, outcome_hash, outcome_document
      FROM public.company_decision_episode_events
     WHERE company_id = NEW.company_id
       AND episode_id = NEW.source_decision_episode_id
       AND event_kind = 'outcome_observed'
       AND event_document #>> '{body,observation_id}' = NEW.source_outcome_observation_id::text
       AND event_document #>> '{body,status}' = 'mature'
     ORDER BY sequence DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'improvement episode requires the named mature decision outcome'
            USING ERRCODE = '23503';
    END IF;

    SELECT sequence, event_hash, event_document
      INTO learning_sequence, learning_hash, learning_document
      FROM public.company_decision_episode_events
     WHERE company_id = NEW.company_id
       AND episode_id = NEW.source_decision_episode_id
       AND event_kind = 'learning_proposed'
       AND event_document #>> '{body,proposal_id}' = NEW.learning_proposal_id::text
     ORDER BY sequence DESC
     LIMIT 1;
    IF NOT FOUND OR learning_sequence <= outcome_sequence THEN
        RAISE EXCEPTION 'improvement episode requires a later learning proposal from that outcome'
            USING ERRCODE = '23514';
    END IF;

    NEW.source_outcome_sequence := outcome_sequence;
    NEW.source_outcome_event_hash := outcome_hash;
    NEW.source_outcome_document := outcome_document;
    NEW.source_outcome_document_digest := 'sha256:' || pg_catalog.encode(
        pg_catalog.sha256(pg_catalog.convert_to(outcome_document::text, 'UTF8')), 'hex'
    );
    NEW.source_learning_sequence := learning_sequence;
    NEW.source_learning_event_hash := learning_hash;
    NEW.source_learning_document := learning_document;
    NEW.source_learning_document_digest := 'sha256:' || pg_catalog.encode(
        pg_catalog.sha256(pg_catalog.convert_to(learning_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_improvement_evaluation_binding_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_proposal_id UUID;
    canonical_document JSONB;
    source_recorded_at TIMESTAMPTZ;
BEGIN
    SELECT learning_proposal_id INTO v_proposal_id
      FROM public.company_improvement_episodes
     WHERE company_id = NEW.company_id AND id = NEW.episode_id;

    SELECT pg_catalog.jsonb_build_object(
               'schema', 'hsm.company_os.improvement_evaluation_source.v1',
               'id', run.id,
               'proposal_id', run.proposal_id,
               'pack_id', run.pack_id,
               'stage', run.stage,
               'result', run.result,
               'passed', run.passed,
               'created_at', run.created_at
           ), run.created_at
      INTO canonical_document, source_recorded_at
      FROM public.si_eval_runs run
     WHERE run.company_id = NEW.company_id
       AND run.id = NEW.source_eval_run_id
       AND run.proposal_id = v_proposal_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'improvement evaluation does not belong to the learning proposal'
            USING ERRCODE = '23503';
    END IF;
    IF NEW.bound_at < source_recorded_at THEN
        RAISE EXCEPTION 'improvement evaluation binding predates its source'
            USING ERRCODE = '23514';
    END IF;
    NEW.source_document := canonical_document;
    NEW.source_digest := 'sha256:' || pg_catalog.encode(
        pg_catalog.sha256(pg_catalog.convert_to(canonical_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_improvement_promotion_binding_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_proposal_id UUID;
    canonical_document JSONB;
    canonical_skill_id UUID;
    source_recorded_at TIMESTAMPTZ;
BEGIN
    SELECT learning_proposal_id INTO v_proposal_id
      FROM public.company_improvement_episodes
     WHERE company_id = NEW.company_id AND id = NEW.episode_id;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_improvement_evaluation_bindings evaluation
         WHERE evaluation.company_id = NEW.company_id
           AND evaluation.episode_id = NEW.episode_id
           AND (evaluation.source_document ->> 'passed')::boolean
    ) THEN
        RAISE EXCEPTION 'improvement promotion requires a passing bound evaluation'
            USING ERRCODE = '23514';
    END IF;

    SELECT pg_catalog.jsonb_build_object(
               'schema', 'hsm.company_os.improvement_promotion_source.v1',
               'id', promotion.id,
               'proposal_id', promotion.self_improvement_proposal_id,
               'status', promotion.status,
               'verifier', promotion.verifier,
               'verified_at', promotion.verified_at,
               'promoted_skill_id', promotion.promoted_skill_id,
               'skill_content_digest', promotion.skill_content_digest,
               'evidence_trace_ids', promotion.evidence_trace_ids,
               'evidence_task_ids', promotion.evidence_task_ids,
               'regression_eval_run_id', promotion.regression_eval_run_id
           ), promotion.promoted_skill_id, promotion.updated_at
      INTO canonical_document, canonical_skill_id, source_recorded_at
      FROM public.trace_skill_promotions promotion
     WHERE promotion.company_id = NEW.company_id
       AND promotion.id = NEW.source_promotion_id
       AND promotion.self_improvement_proposal_id = v_proposal_id
       AND promotion.status = 'promoted'
       AND promotion.promoted_skill_id IS NOT NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'improvement promotion is not canonical promoted evidence'
            USING ERRCODE = '23503';
    END IF;
    IF NEW.bound_at < source_recorded_at THEN
        RAISE EXCEPTION 'improvement promotion binding predates its source'
            USING ERRCODE = '23514';
    END IF;
    NEW.promoted_skill_id := canonical_skill_id;
    NEW.source_document := canonical_document;
    NEW.source_digest := 'sha256:' || pg_catalog.encode(
        pg_catalog.sha256(pg_catalog.convert_to(canonical_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_improvement_successor_binding_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_proposal_id UUID;
    canonical_document JSONB;
    canonical_skill_id UUID;
    canonical_exposure_run_id UUID;
    canonical_apply_id UUID;
    source_recorded_at TIMESTAMPTZ;
BEGIN
    SELECT learning_proposal_id INTO v_proposal_id
      FROM public.company_improvement_episodes
     WHERE company_id = NEW.company_id AND id = NEW.episode_id;

    SELECT pg_catalog.jsonb_build_object(
               'schema', 'hsm.company_os.improvement_successor_source.v1',
               'id', cycle.id,
               'proposal_id', cycle.proposal_id,
               'eval_run_id', cycle.eval_run_id,
               'promotion_id', cycle.promotion_id,
               'promoted_skill_id', cycle.promoted_skill_id,
               'exposure_run_id', cycle.exposure_run_id,
               'exposure_trace_id', cycle.exposure_trace_id,
               'outcome_apply_id', cycle.outcome_apply_id,
               'evidence_digest', cycle.evidence_digest,
               'created_at', cycle.created_at
           ), cycle.promoted_skill_id, cycle.exposure_run_id,
           cycle.outcome_apply_id, cycle.created_at
      INTO canonical_document, canonical_skill_id, canonical_exposure_run_id,
           canonical_apply_id, source_recorded_at
      FROM public.company_observed_si_cycles cycle
     WHERE cycle.company_id = NEW.company_id
       AND cycle.id = NEW.source_cycle_id
       AND cycle.proposal_id = v_proposal_id
       AND EXISTS (
           SELECT 1 FROM public.company_improvement_evaluation_bindings evaluation
            WHERE evaluation.company_id = NEW.company_id
              AND evaluation.episode_id = NEW.episode_id
              AND evaluation.source_eval_run_id = cycle.eval_run_id
              AND (evaluation.source_document ->> 'passed')::boolean
       )
       AND EXISTS (
           SELECT 1 FROM public.company_improvement_promotion_bindings promotion
            WHERE promotion.company_id = NEW.company_id
              AND promotion.episode_id = NEW.episode_id
              AND promotion.source_promotion_id = cycle.promotion_id
              AND promotion.promoted_skill_id = cycle.promoted_skill_id
       );
    IF NOT FOUND THEN
        RAISE EXCEPTION 'improvement successor requires one fully bound observed cycle'
            USING ERRCODE = '23503';
    END IF;
    IF NEW.bound_at < source_recorded_at THEN
        RAISE EXCEPTION 'improvement successor binding predates its source'
            USING ERRCODE = '23514';
    END IF;
    NEW.promoted_skill_id := canonical_skill_id;
    NEW.exposure_run_id := canonical_exposure_run_id;
    NEW.outcome_apply_id := canonical_apply_id;
    NEW.source_document := canonical_document;
    NEW.source_digest := 'sha256:' || pg_catalog.encode(
        pg_catalog.sha256(pg_catalog.convert_to(canonical_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_improvement_episodes_validate
    BEFORE INSERT ON public.company_improvement_episodes
    FOR EACH ROW EXECUTE FUNCTION public.company_improvement_episode_validate();
CREATE TRIGGER company_improvement_evaluation_bindings_validate
    BEFORE INSERT ON public.company_improvement_evaluation_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_improvement_evaluation_binding_validate();
CREATE TRIGGER company_improvement_promotion_bindings_validate
    BEFORE INSERT ON public.company_improvement_promotion_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_improvement_promotion_binding_validate();
CREATE TRIGGER company_improvement_successor_bindings_validate
    BEFORE INSERT ON public.company_improvement_successor_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_improvement_successor_binding_validate();

CREATE TRIGGER company_improvement_episodes_append_only
    BEFORE UPDATE OR DELETE ON public.company_improvement_episodes
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();
CREATE TRIGGER company_improvement_evaluation_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_improvement_evaluation_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();
CREATE TRIGGER company_improvement_promotion_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_improvement_promotion_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();
CREATE TRIGGER company_improvement_successor_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_improvement_successor_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

ALTER TABLE public.company_improvement_episodes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_improvement_episodes FORCE ROW LEVEL SECURITY;
CREATE POLICY company_improvement_episodes_tenant_isolation
ON public.company_improvement_episodes
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_improvement_evaluation_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_improvement_evaluation_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_improvement_evaluation_bindings_tenant_isolation
ON public.company_improvement_evaluation_bindings
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_improvement_promotion_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_improvement_promotion_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_improvement_promotion_bindings_tenant_isolation
ON public.company_improvement_promotion_bindings
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_improvement_successor_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_improvement_successor_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_improvement_successor_bindings_tenant_isolation
ON public.company_improvement_successor_bindings
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON
            public.company_improvement_episodes,
            public.company_improvement_evaluation_bindings,
            public.company_improvement_promotion_bindings,
            public.company_improvement_successor_bindings
        TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON
            public.company_improvement_episodes,
            public.company_improvement_evaluation_bindings,
            public.company_improvement_promotion_bindings,
            public.company_improvement_successor_bindings
        TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON
            public.company_improvement_episodes,
            public.company_improvement_evaluation_bindings,
            public.company_improvement_promotion_bindings,
            public.company_improvement_successor_bindings
        TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON
            public.company_improvement_episodes,
            public.company_improvement_evaluation_bindings,
            public.company_improvement_promotion_bindings,
            public.company_improvement_successor_bindings
        TO hsm_admin;
    END IF;
END
$$;

COMMENT ON TABLE public.company_improvement_episodes IS
    'Immutable attribution root from a mature decision outcome and inert learning proposal to a protected evaluator and bounded search budget; grants no promotion authority.';
COMMENT ON TABLE public.company_improvement_evaluation_bindings IS
    'Canonical evaluation evidence linked to an Improvement Episode.';
COMMENT ON TABLE public.company_improvement_promotion_bindings IS
    'Canonical external promotion evidence linked after a passing evaluation; this table does not perform promotion.';
COMMENT ON TABLE public.company_improvement_successor_bindings IS
    'Canonical observed-successor evidence proving promoted state was inherited and later measured.';
