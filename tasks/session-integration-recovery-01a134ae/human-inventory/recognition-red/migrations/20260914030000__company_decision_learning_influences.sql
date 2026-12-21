-- Governed consumption of qualified Improvement Episodes by later decisions.
--
-- An influence is evidence that one already-qualified learning was supplied to
-- one recommendation. It cannot promote a candidate, change runtime policy,
-- resolve the decision, or execute an effect.

CREATE VIEW public.company_qualified_decision_learnings
WITH (security_invoker = true)
AS
SELECT episode.company_id,
       episode.id AS improvement_episode_id,
       episode.source_decision_episode_id,
       episode.learning_proposal_id,
       episode.source_learning_document #>> '{body,target_policy_ref}' AS target_policy_ref,
       episode.source_learning_document #>> '{body,hypothesis}' AS hypothesis,
       episode.source_learning_document #>> '{body,change_summary}' AS change_summary,
       episode.source_outcome_document_digest,
       episode.source_learning_document_digest,
       evaluation.id AS evaluation_binding_id,
       evaluation.source_eval_run_id,
       evaluation.source_digest AS evaluation_digest,
       promotion.id AS promotion_binding_id,
       promotion.source_promotion_id,
       promotion.promoted_skill_id,
       promotion.source_digest AS promotion_digest,
       successor.id AS successor_binding_id,
       successor.source_cycle_id,
       successor.source_digest AS successor_digest,
       greatest(
           evaluation.bound_at,
           promotion.bound_at,
           successor.bound_at
       ) AS qualified_at
  FROM public.company_improvement_episodes episode
  JOIN public.company_improvement_successor_bindings successor
    ON successor.company_id = episode.company_id
   AND successor.episode_id = episode.id
  JOIN public.company_improvement_evaluation_bindings evaluation
    ON evaluation.company_id = episode.company_id
   AND evaluation.episode_id = episode.id
   AND evaluation.source_eval_run_id =
       (successor.source_document ->> 'eval_run_id')::uuid
   AND (evaluation.source_document ->> 'passed')::boolean
   AND evaluation.bound_by <> episode.opened_by
  JOIN public.company_improvement_promotion_bindings promotion
    ON promotion.company_id = episode.company_id
   AND promotion.episode_id = episode.id
   AND promotion.source_promotion_id =
       (successor.source_document ->> 'promotion_id')::uuid
   AND promotion.promoted_skill_id = successor.promoted_skill_id
   AND promotion.source_document ->> 'status' = 'promoted'
   AND nullif(btrim(promotion.source_document ->> 'verifier'), '') IS NOT NULL
   AND promotion.source_document ->> 'verifier' <> episode.opened_by;

CREATE TABLE public.company_decision_learning_influences (
    company_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    decision_episode_id UUID NOT NULL,
    recommendation_sequence BIGINT NOT NULL CHECK (recommendation_sequence > 0),
    improvement_episode_id UUID NOT NULL,
    source_decision_episode_id UUID NOT NULL,
    learning_proposal_id UUID NOT NULL,
    target_policy_ref TEXT NOT NULL CHECK (char_length(btrim(target_policy_ref)) > 0),
    hypothesis TEXT NOT NULL CHECK (char_length(btrim(hypothesis)) > 0),
    change_summary TEXT NOT NULL CHECK (char_length(btrim(change_summary)) > 0),
    source_outcome_document_digest TEXT NOT NULL CHECK (
        source_outcome_document_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    source_learning_document_digest TEXT NOT NULL CHECK (
        source_learning_document_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    evaluation_binding_id UUID NOT NULL,
    evaluation_digest TEXT NOT NULL CHECK (evaluation_digest ~ '^sha256:[0-9a-f]{64}$'),
    promotion_binding_id UUID NOT NULL,
    promotion_digest TEXT NOT NULL CHECK (promotion_digest ~ '^sha256:[0-9a-f]{64}$'),
    promoted_skill_id UUID NOT NULL,
    successor_binding_id UUID NOT NULL,
    successor_digest TEXT NOT NULL CHECK (successor_digest ~ '^sha256:[0-9a-f]{64}$'),
    influenced_by TEXT NOT NULL CHECK (char_length(btrim(influenced_by)) > 0),
    influenced_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (
        company_id,
        decision_episode_id,
        recommendation_sequence,
        improvement_episode_id
    ),
    CONSTRAINT company_decision_learning_influence_recommendation_fk
        FOREIGN KEY (company_id, decision_episode_id, recommendation_sequence)
        REFERENCES public.company_decision_episode_events(company_id, episode_id, sequence)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_learning_influence_improvement_fk
        FOREIGN KEY (company_id, improvement_episode_id)
        REFERENCES public.company_improvement_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_learning_influence_evaluation_fk
        FOREIGN KEY (company_id, evaluation_binding_id)
        REFERENCES public.company_improvement_evaluation_bindings(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_learning_influence_promotion_fk
        FOREIGN KEY (company_id, promotion_binding_id)
        REFERENCES public.company_improvement_promotion_bindings(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_learning_influence_successor_fk
        FOREIGN KEY (company_id, successor_binding_id)
        REFERENCES public.company_improvement_successor_bindings(company_id, id)
        ON DELETE RESTRICT
);

CREATE INDEX company_decision_learning_influences_decision_idx
    ON public.company_decision_learning_influences(
        company_id, decision_episode_id, recommendation_sequence, influenced_at, id
    );

CREATE OR REPLACE FUNCTION public.company_decision_learning_influence_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    qualified public.company_qualified_decision_learnings%ROWTYPE;
    recommendation_kind TEXT;
    recommendation_document JSONB;
    recommendation_recorded_at TIMESTAMPTZ;
BEGIN
    SELECT * INTO qualified
      FROM public.company_qualified_decision_learnings learning
     WHERE learning.company_id = NEW.company_id
       AND learning.improvement_episode_id = NEW.improvement_episode_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'decision learning influence requires a fully qualified improvement episode'
            USING ERRCODE = '23503';
    END IF;

    SELECT event_kind, event_document, recorded_at
      INTO recommendation_kind, recommendation_document, recommendation_recorded_at
      FROM public.company_decision_episode_events
     WHERE company_id = NEW.company_id
       AND episode_id = NEW.decision_episode_id
       AND sequence = NEW.recommendation_sequence;
    IF NOT FOUND OR recommendation_kind <> 'recommendation_recorded' THEN
        RAISE EXCEPTION 'decision learning influence requires a recommendation event'
            USING ERRCODE = '23514';
    END IF;
    IF recommendation_recorded_at < qualified.qualified_at
       OR (recommendation_document #>> '{body,recommended_at}')::timestamptz
          < qualified.qualified_at
       OR NEW.influenced_at < qualified.qualified_at THEN
        RAISE EXCEPTION 'decision learning influence predates qualification evidence'
            USING ERRCODE = '23514';
    END IF;

    NEW.source_decision_episode_id := qualified.source_decision_episode_id;
    NEW.learning_proposal_id := qualified.learning_proposal_id;
    NEW.target_policy_ref := qualified.target_policy_ref;
    NEW.hypothesis := qualified.hypothesis;
    NEW.change_summary := qualified.change_summary;
    NEW.source_outcome_document_digest := qualified.source_outcome_document_digest;
    NEW.source_learning_document_digest := qualified.source_learning_document_digest;
    NEW.evaluation_binding_id := qualified.evaluation_binding_id;
    NEW.evaluation_digest := qualified.evaluation_digest;
    NEW.promotion_binding_id := qualified.promotion_binding_id;
    NEW.promotion_digest := qualified.promotion_digest;
    NEW.promoted_skill_id := qualified.promoted_skill_id;
    NEW.successor_binding_id := qualified.successor_binding_id;
    NEW.successor_digest := qualified.successor_digest;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_decision_learning_influences_validate
    BEFORE INSERT ON public.company_decision_learning_influences
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_learning_influence_validate();
CREATE TRIGGER company_decision_learning_influences_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_learning_influences
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

ALTER TABLE public.company_decision_learning_influences ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_learning_influences FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_learning_influences_tenant_isolation
ON public.company_decision_learning_influences
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_qualified_decision_learnings TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_decision_learning_influences TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON
            public.company_qualified_decision_learnings,
            public.company_decision_learning_influences
        TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON
            public.company_qualified_decision_learnings,
            public.company_decision_learning_influences
        TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_qualified_decision_learnings TO hsm_admin;
        GRANT ALL ON public.company_decision_learning_influences TO hsm_admin;
    END IF;
END
$$;

COMMENT ON VIEW public.company_qualified_decision_learnings IS
    'Read-only learning consumer feed: only Improvement Episodes with independent passing evaluation, independently verified promotion, and matching observed-successor evidence.';
COMMENT ON TABLE public.company_decision_learning_influences IS
    'Append-only attribution showing which fully qualified learning was supplied to one later recommendation; grants no policy, resolution, promotion, or execution authority.';
