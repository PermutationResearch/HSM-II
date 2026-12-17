-- Named, versioned pointers to immutable executable-plan envelopes.
-- Plan content remains in company_executable_plans; this catalog gives a
-- company a discoverable workbench without making executable content mutable.

CREATE TABLE public.company_workbench_helper_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    helper_name TEXT NOT NULL CHECK (helper_name ~ '^[a-z][a-z0-9_-]{0,63}$'),
    version BIGINT NOT NULL CHECK (version > 0),
    description TEXT NOT NULL CHECK (length(description) BETWEEN 1 AND 512),
    plan_digest TEXT NOT NULL,
    registered_by TEXT NOT NULL CHECK (length(registered_by) BETWEEN 1 AND 256),
    registration_event_id UUID NOT NULL,
    registered_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_workbench_helper_version_uq
        UNIQUE (company_id, helper_name, version),
    CONSTRAINT company_workbench_helper_plan_fk
        FOREIGN KEY (company_id, plan_digest)
        REFERENCES public.company_executable_plans(company_id, plan_digest)
        ON DELETE RESTRICT,
    CONSTRAINT company_workbench_helper_event_fk
        FOREIGN KEY (company_id, registration_event_id)
        REFERENCES public.governance_events_stored(company_id, id)
        ON DELETE RESTRICT
);

COMMENT ON TABLE public.company_workbench_helper_versions IS
    'Append-only named company helpers pointing to immutable, validated ExecutablePlan envelopes.';

CREATE INDEX company_workbench_helper_latest_idx
    ON public.company_workbench_helper_versions(company_id, helper_name, version DESC);

CREATE OR REPLACE FUNCTION public.company_workbench_helper_versions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'company_workbench_helper_versions is append-only; % is forbidden', TG_OP
        USING ERRCODE = '55000';
END;
$$;

REVOKE ALL ON FUNCTION public.company_workbench_helper_versions_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_workbench_helper_versions_append_only
    BEFORE UPDATE OR DELETE ON public.company_workbench_helper_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_workbench_helper_versions_forbid_mutation();

ALTER TABLE public.company_workbench_helper_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_workbench_helper_versions FORCE ROW LEVEL SECURITY;

CREATE POLICY company_workbench_helper_versions_tenant_isolation
    ON public.company_workbench_helper_versions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_workbench_helper_versions FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_workbench_helper_versions TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_workbench_helper_versions TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_workbench_helper_versions TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_workbench_helper_versions TO hsm_admin;
    END IF;
END
$$;
