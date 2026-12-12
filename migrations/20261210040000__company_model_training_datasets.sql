-- A proposal pins the exact dataset presented to a reviewer. A terminal review
-- can bind only that same tenant, proposal ID, and dataset digest.
CREATE TABLE public.company_model_training_datasets (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    dataset_digest TEXT NOT NULL CHECK (dataset_digest ~ '^sha256:[0-9a-f]{64}$'),
    document JSONB NOT NULL,
    proposed_by TEXT NOT NULL CHECK (length(btrim(proposed_by)) > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, dataset_digest),
    UNIQUE (company_id, id, dataset_digest),
    CONSTRAINT company_model_training_dataset_document CHECK (
        CASE WHEN jsonb_typeof(document) = 'object'
            AND jsonb_typeof(document->'rules') = 'array'
            AND jsonb_typeof(document->'train') = 'array'
            AND jsonb_typeof(document->'held_out') = 'array'
        THEN (
            document->>'company_id' = company_id::text
            AND document->>'schema' = 'hsm.company_os.training_dataset.v1'
            AND document->>'purpose' = 'model_training'
            AND document->>'split_algorithm' = 'sha256-task-or-episode-v1'
            AND jsonb_array_length(document->'rules') BETWEEN 1 AND 32
            AND jsonb_array_length(document->'train') > 0
            AND jsonb_array_length(document->'held_out') > 0
            AND jsonb_array_length(document->'train') + jsonb_array_length(document->'held_out') <= 128
        ) IS TRUE ELSE FALSE END
    )
);

CREATE TABLE public.company_model_training_dataset_reviews (
    company_id UUID NOT NULL,
    dataset_id UUID NOT NULL,
    dataset_digest TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('approve', 'reject')),
    reviewed_by TEXT NOT NULL,
    reviewer_membership_id UUID NOT NULL,
    reviewer_human_identity_id UUID NOT NULL,
    note TEXT NOT NULL CHECK (length(btrim(note)) BETWEEN 1 AND 8192),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, dataset_id),
    CHECK (reviewed_by = 'human-membership:' || reviewer_membership_id::text),
    CONSTRAINT company_model_training_dataset_review_source_fk
        FOREIGN KEY (company_id, dataset_id, dataset_digest)
        REFERENCES public.company_model_training_datasets(company_id, id, dataset_digest)
        ON DELETE CASCADE
);

CREATE TRIGGER company_model_training_datasets_append_only
    BEFORE UPDATE OR DELETE ON public.company_model_training_datasets
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_model_training_dataset_reviews_append_only
    BEFORE UPDATE OR DELETE ON public.company_model_training_dataset_reviews
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_model_training_dataset_review_human_decider
    BEFORE INSERT ON public.company_model_training_dataset_reviews
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('reviewed_by');

ALTER TABLE public.company_model_training_datasets ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_training_datasets FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_training_dataset_reviews ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_training_dataset_reviews FORCE ROW LEVEL SECURITY;

CREATE POLICY company_model_training_datasets_tenant_isolation
    ON public.company_model_training_datasets
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_model_training_dataset_reviews_tenant_isolation
    ON public.company_model_training_dataset_reviews
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_model_training_datasets, public.company_model_training_dataset_reviews
    FROM PUBLIC, hsm_company_runtime, hsm_company_readonly;
GRANT SELECT, INSERT ON public.company_model_training_datasets, public.company_model_training_dataset_reviews
    TO hsm_company_runtime;
GRANT SELECT ON public.company_model_training_datasets, public.company_model_training_dataset_reviews
    TO hsm_company_readonly;

COMMENT ON TABLE public.company_model_training_datasets IS
    'Immutable tenant training data and ontology pins presented for exact-digest review.';
COMMENT ON TABLE public.company_model_training_dataset_reviews IS
    'One terminal human review per exact tenant dataset. Reviewer IDs preserve historical attribution.';
