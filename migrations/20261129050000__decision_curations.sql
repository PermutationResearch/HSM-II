-- Curation interprets an exact canonical decision history. It grants neither
-- execution authority nor permission to activate learning or runtime changes.
ALTER TABLE public.company_eval_packs
    ADD CONSTRAINT company_eval_packs_company_id_id_key UNIQUE (company_id, id);

CREATE TABLE public.company_decision_curations (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    episode_id UUID NOT NULL,
    source_head_sequence BIGINT NOT NULL CHECK (source_head_sequence > 0),
    source_head_hash TEXT NOT NULL CHECK (source_head_hash ~ '^sha256:[0-9a-f]{64}$'),
    kind TEXT NOT NULL CHECK (kind IN ('exception_context','reusable_decision','system_change')),
    document JSONB NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    content_digest TEXT NOT NULL CHECK (content_digest ~ '^sha256:[0-9a-f]{64}$'),
    curated_by TEXT NOT NULL CHECK (length(btrim(curated_by)) > 0),
    curator_membership_id UUID,
    curator_human_identity_id UUID,
    governance JSONB NOT NULL CHECK (jsonb_typeof(governance) = 'object'),
    eval_case_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    CHECK ((kind = 'reusable_decision') = (eval_case_id IS NOT NULL)),
    CHECK ((curator_membership_id IS NULL) = (curator_human_identity_id IS NULL)),
    CHECK (document->'curation'->>'kind' = kind),
    CHECK ((document->>'expected_head_sequence')::bigint = source_head_sequence),
    CHECK (document->>'expected_head_hash' = source_head_hash),
    CONSTRAINT company_decision_curation_episode_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_decision_curation_source_event_fk
        FOREIGN KEY (company_id, episode_id, source_head_sequence)
        REFERENCES public.company_decision_episode_events(company_id, episode_id, sequence),
    CONSTRAINT company_decision_curation_eval_tenant_fk
        FOREIGN KEY (company_id, eval_case_id)
        REFERENCES public.company_eval_packs(company_id, id)
);
CREATE INDEX company_decision_curations_episode_idx
    ON public.company_decision_curations(company_id, episode_id, created_at DESC, id);
CREATE INDEX company_decision_curations_company_created_idx
    ON public.company_decision_curations(company_id, created_at DESC, id);
CREATE INDEX company_decision_curations_eval_idx
    ON public.company_decision_curations(company_id, eval_case_id) WHERE eval_case_id IS NOT NULL;

CREATE TABLE public.company_decision_curation_reviews (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    curation_id UUID NOT NULL,
    expected_curation_digest TEXT NOT NULL CHECK (expected_curation_digest ~ '^sha256:[0-9a-f]{64}$'),
    decision TEXT NOT NULL CHECK (decision IN ('approve','reject')),
    reviewed_by TEXT NOT NULL CHECK (length(btrim(reviewed_by)) > 0),
    reviewer_membership_id UUID NOT NULL,
    reviewer_human_identity_id UUID NOT NULL,
    governance JSONB NOT NULL CHECK (jsonb_typeof(governance) = 'object'),
    note TEXT NOT NULL CHECK (length(btrim(note)) BETWEEN 1 AND 8192),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, curation_id),
    UNIQUE (company_id, curation_id, id),
    CONSTRAINT company_decision_curation_review_source_fk
        FOREIGN KEY (company_id, curation_id)
        REFERENCES public.company_decision_curations(company_id, id) ON DELETE CASCADE
);

CREATE TABLE public.company_decision_curation_promotions (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    curation_id UUID NOT NULL,
    review_id UUID NOT NULL,
    episode_id UUID NOT NULL,
    learning_proposal_id UUID NOT NULL,
    learning_sequence BIGINT NOT NULL CHECK (learning_sequence > 0),
    learning_event_hash TEXT NOT NULL CHECK (learning_event_hash ~ '^sha256:[0-9a-f]{64}$'),
    promoted_by TEXT NOT NULL CHECK (length(btrim(promoted_by)) > 0),
    promoter_membership_id UUID NOT NULL,
    promoter_human_identity_id UUID NOT NULL,
    governance JSONB NOT NULL CHECK (jsonb_typeof(governance) = 'object'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, curation_id),
    UNIQUE (company_id, episode_id, learning_proposal_id),
    CONSTRAINT company_decision_curation_promotion_source_fk
        FOREIGN KEY (company_id, curation_id)
        REFERENCES public.company_decision_curations(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_decision_curation_promotion_review_fk
        FOREIGN KEY (company_id, curation_id, review_id)
        REFERENCES public.company_decision_curation_reviews(company_id, curation_id, id),
    CONSTRAINT company_decision_curation_promotion_episode_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id),
    CONSTRAINT company_decision_curation_promotion_event_fk
        FOREIGN KEY (company_id, episode_id, learning_sequence)
        REFERENCES public.company_decision_episode_events(company_id, episode_id, sequence)
);
CREATE INDEX company_decision_curation_promotions_event_idx
    ON public.company_decision_curation_promotions(company_id, episode_id, learning_sequence);

CREATE FUNCTION public.company_decision_curation_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF public.company_erasure_cascade_permits(OLD.company_id) THEN
            RETURN OLD;
        END IF;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = '55000';
END;
$$;
REVOKE ALL ON FUNCTION public.company_decision_curation_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_decision_curations_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_curations
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_decision_curation_reviews_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_curation_reviews
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_decision_curation_promotions_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_curation_promotions
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_decision_curation_reviews_human_decider
    BEFORE INSERT ON public.company_decision_curation_reviews
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('reviewed_by');
CREATE TRIGGER company_decision_curation_promotions_human_decider
    BEFORE INSERT ON public.company_decision_curation_promotions
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('promoted_by');

ALTER TABLE public.company_decision_curations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_curations FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_curation_reviews ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_curation_reviews FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_curation_promotions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_curation_promotions FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_curations_tenant_isolation
    ON public.company_decision_curations
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_decision_curation_reviews_tenant_isolation
    ON public.company_decision_curation_reviews
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_decision_curation_promotions_tenant_isolation
    ON public.company_decision_curation_promotions
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_decision_curations, public.company_decision_curation_reviews,
    public.company_decision_curation_promotions FROM PUBLIC, hsm_company_runtime, hsm_company_readonly;
GRANT SELECT, INSERT ON public.company_decision_curations, public.company_decision_curation_reviews,
    public.company_decision_curation_promotions TO hsm_company_runtime;
GRANT SELECT ON public.company_decision_curations, public.company_decision_curation_reviews,
    public.company_decision_curation_promotions TO hsm_company_readonly;

COMMENT ON TABLE public.company_decision_curations IS
    'Immutable interpretations of pinned decision history; exceptions grant no authority and reusable cases change only the eval dataset.';
COMMENT ON TABLE public.company_decision_curation_reviews IS
    'Terminal exact-digest human reviews of inert system-change curations. Identity UUIDs are historical attribution, not live authority.';
COMMENT ON TABLE public.company_decision_curation_promotions IS
    'Reviewed handoff to canonical proposed learning, never activation or execution authority.';
