-- Immutable, tenant-scoped registry for canonical ExecutablePlan envelopes.
--
-- A child-plan edge carries only a digest.  The runtime therefore needs a
-- durable registry keyed by that digest rather than an in-memory map, a source
-- file path, or mutable frontend source.  Registration is content-addressed:
-- the Rust boundary validates the envelope and this table repeats its stable
-- identity facts as database checks.  The registration governance event and
-- registry row commit in one transaction.

CREATE TABLE public.company_executable_plans (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    plan_digest TEXT NOT NULL CHECK (plan_digest ~ '^sha256:[0-9a-f]{64}$'),
    input_digest TEXT NOT NULL CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$'),
    task_id UUID,
    registry_schema TEXT NOT NULL DEFAULT 'hsm.company_os.executable_plan_registry.v1',
    plan_content_digest TEXT NOT NULL CHECK (plan_content_digest ~ '^sha256:[0-9a-f]{64}$'),
    plan JSONB NOT NULL,
    registration_event_id UUID NOT NULL,
    registered_by TEXT NOT NULL CHECK (length(registered_by) BETWEEN 1 AND 256),
    registered_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_executable_plans_company_digest_uq UNIQUE (company_id, plan_digest),
    CONSTRAINT company_executable_plans_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_executable_plans_event_fk
        FOREIGN KEY (company_id, registration_event_id)
        REFERENCES public.governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_executable_plans_shape_ck CHECK (
        registry_schema = 'hsm.company_os.executable_plan_registry.v1'
        AND jsonb_typeof(plan) = 'object'
        AND plan->>'schema' = 'hsm.company_os.executable_plan.v1'
        AND plan->>'planDigest' = plan_digest
        AND plan->>'inputDigest' = input_digest
        AND plan->>'companyId' = company_id::text
        AND (plan->>'taskId') IS NOT DISTINCT FROM task_id::text
    )
);

COMMENT ON TABLE public.company_executable_plans IS
    'Immutable content-addressed ExecutablePlan envelopes. Child-plan runtime resolution is tenant-scoped by (company_id, plan_digest).';

CREATE INDEX company_executable_plans_task_idx
    ON public.company_executable_plans(company_id, task_id)
    WHERE task_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_executable_plans_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'company_executable_plans is append-only; % is forbidden', TG_OP
        USING ERRCODE = '55000';
END;
$$;

REVOKE ALL ON FUNCTION public.company_executable_plans_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_executable_plans_append_only
    BEFORE UPDATE OR DELETE ON public.company_executable_plans
    FOR EACH ROW EXECUTE FUNCTION public.company_executable_plans_forbid_mutation();

ALTER TABLE public.company_executable_plans ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_executable_plans FORCE ROW LEVEL SECURITY;

CREATE POLICY company_executable_plans_tenant_isolation
    ON public.company_executable_plans
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_executable_plans FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_executable_plans TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_executable_plans TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_executable_plans TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_executable_plans TO hsm_admin;
    END IF;
END
$$;
