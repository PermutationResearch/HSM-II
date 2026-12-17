-- One append-only admission receipt joining the authority/evidence domains that
-- must agree before a canonical Company OS worker run can start.  The receipt
-- owns no additional execution authority: it is written in the same tenant
-- transaction as the run and makes the already-enforced decisions explicit,
-- reconstructable, and queryable from one seam.

CREATE TABLE public.company_governed_execution_admissions (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    task_id UUID NOT NULL,
    admission_id UUID NOT NULL DEFAULT gen_random_uuid(),
    schema TEXT NOT NULL DEFAULT 'hsm.company_os.governed_execution_admission.v1',
    task_event_version BIGINT NOT NULL CHECK (task_event_version > 0),
    execution_envelope_digest TEXT NOT NULL CHECK (
        execution_envelope_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    evidence JSONB NOT NULL,
    admitted_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, run_id),
    UNIQUE (admission_id),
    CONSTRAINT company_governed_execution_admission_run_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, task_id, id) ON DELETE CASCADE,
    CONSTRAINT company_governed_execution_admission_shape_ck CHECK (
        schema = 'hsm.company_os.governed_execution_admission.v1'
        AND jsonb_typeof(evidence) = 'object'
        AND evidence->>'schema' = schema
        AND jsonb_typeof(evidence->'tenant') = 'object'
        AND jsonb_typeof(evidence->'work_state') = 'object'
        AND jsonb_typeof(evidence->'accountability') = 'object'
        AND jsonb_typeof(evidence->'human_gate') = 'object'
        AND jsonb_typeof(evidence->'budget') = 'object'
        AND jsonb_typeof(evidence->'provenance') = 'object'
        AND jsonb_typeof(evidence->'memory') = 'object'
        AND jsonb_typeof(evidence->'enterprise_context') = 'object'
        AND jsonb_typeof(evidence->'economics') = 'object'
        AND (evidence#>>'{tenant,company_id}') IS NOT DISTINCT FROM company_id::text
        AND (evidence#>>'{tenant,task_id}') IS NOT DISTINCT FROM task_id::text
        AND (evidence#>>'{tenant,run_id}') IS NOT DISTINCT FROM run_id::text
        AND (evidence#>>'{work_state,aggregate_version}')::bigint = task_event_version
        AND (evidence#>>'{work_state,projection}') IS NOT DISTINCT FROM 'in_sync'
        AND (evidence#>>'{human_gate,status}') IS NOT DISTINCT FROM 'cleared'
        AND (evidence#>>'{budget,status}') IS NOT DISTINCT FROM 'enforced'
        AND (evidence#>>'{provenance,status}') IS NOT DISTINCT FROM 'recorded'
        AND (evidence#>>'{memory,status}') IS NOT NULL
        AND evidence#>>'{memory,status}' IN ('bound', 'explicitly_omitted')
        AND (evidence#>>'{enterprise_context,status}') IS NOT NULL
        AND evidence#>>'{enterprise_context,status}' IN ('bound', 'explicitly_omitted')
        AND (evidence#>>'{economics,status}') IS NOT DISTINCT FROM 'stream_bound'
    )
);

COMMENT ON TABLE public.company_governed_execution_admissions IS
    'Immutable cross-domain receipt proving the tenant, replayed task state, accountable agent, human gate, budget policy, provenance, context bindings, and economics stream that admitted one worker run.';

CREATE OR REPLACE FUNCTION public.company_governed_execution_admissions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'company_governed_execution_admissions is append-only; % is forbidden', TG_OP
        USING ERRCODE = '55000';
END;
$$;

REVOKE ALL ON FUNCTION public.company_governed_execution_admissions_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_governed_execution_admissions_append_only
    BEFORE UPDATE OR DELETE ON public.company_governed_execution_admissions
    FOR EACH ROW EXECUTE FUNCTION public.company_governed_execution_admissions_forbid_mutation();

ALTER TABLE public.company_governed_execution_admissions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_governed_execution_admissions FORCE ROW LEVEL SECURITY;

CREATE POLICY company_governed_execution_admissions_tenant_isolation
    ON public.company_governed_execution_admissions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_governed_execution_admissions FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_governed_execution_admissions TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_governed_execution_admissions TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_governed_execution_admissions TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_governed_execution_admissions TO hsm_admin;
    END IF;
END
$$;
