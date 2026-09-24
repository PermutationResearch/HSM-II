-- Reviewed, evidence-backed human working preferences. Events are immutable;
-- only the latest approved/corrected event for a key enters task context.
CREATE TABLE public.company_human_preference_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    event_seq BIGINT GENERATED ALWAYS AS IDENTITY UNIQUE,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    membership_id UUID NOT NULL REFERENCES public.company_human_memberships(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK (category IN ('communication','goal','frustration','preference')),
    preference_key TEXT NOT NULL CHECK (preference_key ~ '^[a-z][a-z0-9_]{0,63}$'),
    value TEXT CHECK (value IS NULL OR octet_length(value) BETWEEN 1 AND 2048),
    action TEXT NOT NULL CHECK (action IN ('propose','approve','reject','correct','retract')),
    evidence_ref TEXT CHECK (evidence_ref IS NULL OR octet_length(evidence_ref) BETWEEN 1 AND 512),
    evidence_excerpt TEXT CHECK (evidence_excerpt IS NULL OR octet_length(evidence_excerpt) BETWEEN 1 AND 1000),
    predecessor_id UUID REFERENCES public.company_human_preference_events(id),
    actor TEXT NOT NULL CHECK (octet_length(actor) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK ((action='propose' AND predecessor_id IS NULL AND value IS NOT NULL AND evidence_ref IS NOT NULL)
        OR (action='correct' AND predecessor_id IS NOT NULL AND value IS NOT NULL AND evidence_ref IS NOT NULL)
        OR (action='approve' AND value IS NOT NULL AND predecessor_id IS NOT NULL)
        OR (action IN ('reject','retract') AND value IS NULL AND predecessor_id IS NOT NULL))
);
CREATE UNIQUE INDEX company_human_memberships_company_identity
    ON public.company_human_memberships(company_id,id);
CREATE UNIQUE INDEX company_human_preference_event_identity
    ON public.company_human_preference_events(company_id,membership_id,category,preference_key,id);
ALTER TABLE public.company_human_preference_events
    ADD CONSTRAINT company_human_preference_subject_fk
    FOREIGN KEY(company_id,membership_id)
    REFERENCES public.company_human_memberships(company_id,id);
ALTER TABLE public.company_human_preference_events
    ADD CONSTRAINT company_human_preference_predecessor_fk
    FOREIGN KEY(company_id,membership_id,category,preference_key,predecessor_id)
    REFERENCES public.company_human_preference_events(company_id,membership_id,category,preference_key,id);
CREATE INDEX company_human_preference_events_subject_key
    ON public.company_human_preference_events(company_id,membership_id,category,preference_key,event_seq DESC);
-- One proposal can receive one decision; one reviewed value can be replaced
-- or retracted once. This also closes concurrent review races across writers.
CREATE UNIQUE INDEX company_human_preference_single_successor
    ON public.company_human_preference_events(predecessor_id)
    WHERE action IN ('approve','reject','correct','retract');

-- A task binds to its initiating human once. Child tasks inherit the binding.
-- There is no arbitrary model-supplied membership selector at context-read time.
CREATE TABLE public.company_task_human_subjects (
    task_id UUID PRIMARY KEY REFERENCES public.tasks(id) ON DELETE CASCADE,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    membership_id UUID NOT NULL REFERENCES public.company_human_memberships(id) ON DELETE CASCADE,
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE UNIQUE INDEX company_tasks_company_identity ON public.tasks(company_id,id);
ALTER TABLE public.company_task_human_subjects
    ADD CONSTRAINT company_task_human_subject_task_fk
    FOREIGN KEY(company_id,task_id) REFERENCES public.tasks(company_id,id);
ALTER TABLE public.company_task_human_subjects
    ADD CONSTRAINT company_task_human_subject_membership_fk
    FOREIGN KEY(company_id,membership_id) REFERENCES public.company_human_memberships(company_id,id);
CREATE INDEX company_task_human_subjects_member
    ON public.company_task_human_subjects(company_id,membership_id);

CREATE OR REPLACE FUNCTION public.company_human_preference_reject_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    -- Preserve normal company/membership deletion cascades while refusing
    -- direct edits to a live member's review history.
    IF TG_OP='DELETE' AND (
        NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id)
        OR NOT EXISTS (SELECT 1 FROM public.company_human_memberships WHERE id=OLD.membership_id)
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'human preference events are append-only' USING ERRCODE='23514';
END $$;
CREATE TRIGGER company_human_preference_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_human_preference_events
    FOR EACH ROW EXECUTE FUNCTION public.company_human_preference_reject_mutation();

ALTER TABLE public.company_human_preference_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_human_preference_events FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_human_preference_events
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
ALTER TABLE public.company_task_human_subjects ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_task_human_subjects FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_task_human_subjects
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_human_preference_events,public.company_task_human_subjects FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT ON public.company_human_preference_events TO hsm_company_runtime;
        GRANT SELECT,INSERT ON public.company_task_human_subjects TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_human_preference_events,public.company_task_human_subjects TO hsm_company_readonly;
    END IF;
END $$;
