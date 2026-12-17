-- Retain the bytes needed for independent promotion replay. This migration
-- records only bodies still available today; missing historical bodies remain
-- unresolved rather than being replaced with today's content.
CREATE TABLE public.company_skill_bodies (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    body_sha256 TEXT NOT NULL,
    body TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, body_sha256),
    CONSTRAINT company_skill_bodies_digest_check CHECK (
        body_sha256 = encode(sha256(convert_to(body, 'UTF8')), 'hex')
    )
);

INSERT INTO public.company_skill_bodies(company_id,body_sha256,body)
SELECT DISTINCT company_id,encode(sha256(convert_to(body,'UTF8')),'hex'),body
FROM public.company_skills
ON CONFLICT DO NOTHING;

CREATE FUNCTION public.company_skill_body_retain()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO public.company_skill_bodies(company_id,body_sha256,body)
    VALUES(NEW.company_id,encode(sha256(convert_to(NEW.body,'UTF8')),'hex'),NEW.body)
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION public.company_skill_body_retain() FROM PUBLIC;
CREATE TRIGGER company_skill_body_retain
    BEFORE INSERT OR UPDATE OF body ON public.company_skills
    FOR EACH ROW EXECUTE FUNCTION public.company_skill_body_retain();

CREATE FUNCTION public.company_retained_evidence_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'retained evidence is append-only; % is forbidden', TG_OP
        USING ERRCODE='check_violation';
END
$$;
REVOKE ALL ON FUNCTION public.company_retained_evidence_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_skill_bodies_append_only
    BEFORE UPDATE OR DELETE ON public.company_skill_bodies
    FOR EACH ROW EXECUTE FUNCTION public.company_retained_evidence_forbid_mutation();
-- This stage is a settled observation, including legacy rows that lack bytes.
-- A fresh evaluation appends a new row; it may not rewrite an earlier verdict.
CREATE TRIGGER si_candidate_effect_evidence_append_only
    BEFORE UPDATE OR DELETE ON public.si_eval_runs
    FOR EACH ROW WHEN (OLD.stage='candidate_effect')
    EXECUTE FUNCTION public.company_retained_evidence_forbid_mutation();

ALTER TABLE public.company_skill_bodies ENABLE ROW LEVEL SECURITY;
-- The owner-only retention trigger must also cover legacy skill writers that
-- do not bind tenant context. Runtime/read roles remain subject to this policy;
-- they cannot insert bodies directly.
CREATE POLICY company_skill_bodies_tenant_isolation ON public.company_skill_bodies
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
REVOKE ALL ON public.company_skill_bodies FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_skill_bodies TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_skill_bodies TO hsm_company_readonly;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_skill_bodies TO hsm_company_reconciler;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') THEN
        GRANT ALL ON public.company_skill_bodies TO hsm_admin;
    END IF;
END
$$;
