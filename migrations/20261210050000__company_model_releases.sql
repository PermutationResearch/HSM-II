-- A release candidate pins a reviewed training dataset and the evidence for
-- one checkpoint. Only an event can select a release for serving.
CREATE TABLE public.company_model_releases (
    company_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    dataset_id UUID NOT NULL,
    checkpoint_digest TEXT NOT NULL CHECK (checkpoint_digest ~ '^sha256:[0-9a-f]{64}$'),
    evidence_digest TEXT NOT NULL CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    evidence JSONB NOT NULL CHECK (jsonb_typeof(evidence) = 'object'),
    proposed_by TEXT NOT NULL CHECK (length(btrim(proposed_by)) > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, evidence_digest),
    CONSTRAINT company_model_releases_dataset_fk
        FOREIGN KEY (company_id, dataset_id)
        REFERENCES public.company_model_training_datasets(company_id, id)
        ON DELETE CASCADE
);

-- The release route serializes transitions under the company authority lock.
-- The greatest sequence within the company is the effective release.
CREATE TABLE public.company_model_release_events (
    company_id UUID NOT NULL,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    kind TEXT NOT NULL CHECK (kind IN ('activate', 'rollback')),
    release_id UUID NOT NULL,
    previous_release_id UUID,
    decision_by TEXT NOT NULL,
    decision_membership_id UUID NOT NULL,
    note TEXT NOT NULL CHECK (length(btrim(note)) BETWEEN 1 AND 8192),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, sequence),
    CHECK ((sequence = 1) = (previous_release_id IS NULL)),
    CHECK (kind = 'activate' OR sequence > 1),
    CHECK (release_id IS DISTINCT FROM previous_release_id),
    CHECK (decision_by = 'human-membership:' || decision_membership_id::text),
    CONSTRAINT company_model_release_events_target_fk
        FOREIGN KEY (company_id, release_id)
        REFERENCES public.company_model_releases(company_id, id)
        ON DELETE CASCADE,
    CONSTRAINT company_model_release_events_previous_fk
        FOREIGN KEY (company_id, previous_release_id)
        REFERENCES public.company_model_releases(company_id, id)
        ON DELETE CASCADE
);

CREATE TRIGGER company_model_releases_append_only
    BEFORE UPDATE OR DELETE ON public.company_model_releases
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_model_release_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_model_release_events
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_curation_forbid_mutation();
CREATE TRIGGER company_model_release_events_human_decider
    BEFORE INSERT ON public.company_model_release_events
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('decision_by');

ALTER TABLE public.company_model_releases ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_releases FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_release_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_model_release_events FORCE ROW LEVEL SECURITY;

CREATE POLICY company_model_releases_tenant_isolation
    ON public.company_model_releases
    USING (company_id = (SELECT public.app_current_company_id()))
    WITH CHECK (company_id = (SELECT public.app_current_company_id()));
CREATE POLICY company_model_release_events_tenant_isolation
    ON public.company_model_release_events
    USING (company_id = (SELECT public.app_current_company_id()))
    WITH CHECK (company_id = (SELECT public.app_current_company_id()));

REVOKE ALL ON public.company_model_releases, public.company_model_release_events
    FROM PUBLIC, hsm_company_runtime, hsm_company_readonly;
GRANT SELECT, INSERT ON public.company_model_releases, public.company_model_release_events
    TO hsm_company_runtime;
GRANT SELECT ON public.company_model_releases, public.company_model_release_events
    TO hsm_company_readonly;

COMMENT ON TABLE public.company_model_releases IS
    'Immutable candidates tying host-staged checkpoint evidence to a tenant training dataset.';
COMMENT ON TABLE public.company_model_release_events IS
    'Append-only human activation and rollback decisions. The highest sequence selects the active release.';
