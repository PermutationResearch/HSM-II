-- Host-authority and provider accounting fields for immutable run receipts.
-- All columns are additive so historical execution events remain replayable.

ALTER TABLE public.run_execution_events
    ADD COLUMN IF NOT EXISTS provider TEXT,
    ADD COLUMN IF NOT EXISTS requested_model TEXT,
    ADD COLUMN IF NOT EXISTS effective_model TEXT,
    ADD COLUMN IF NOT EXISTS model_source TEXT,
    ADD COLUMN IF NOT EXISTS host_model_binding JSONB,
    ADD COLUMN IF NOT EXISTS prompt_tokens BIGINT,
    ADD COLUMN IF NOT EXISTS completion_tokens BIGINT,
    ADD COLUMN IF NOT EXISTS total_tokens BIGINT,
    ADD COLUMN IF NOT EXISTS cost_usd DOUBLE PRECISION;

COMMENT ON COLUMN public.run_execution_events.host_model_binding IS
    'Immutable, non-secret hsm.company_os.host_model_binding.v1 snapshot for this receipt.';
COMMENT ON COLUMN public.run_execution_events.cost_usd IS
    'Provider-reported or gateway-attributed USD cost; NULL means the provider did not report cost.';

CREATE INDEX IF NOT EXISTS idx_run_execution_events_provider_model
    ON public.run_execution_events(company_id, provider, effective_model, ts DESC);

-- A run's host binding is admission authority, not mutable run metadata.  The
-- existing lifecycle trigger still records ordinary status/summary changes;
-- this separate guard makes a later projection update fail closed if it tries
-- to replace or remove the binding (including the copy nested in the native
-- execution envelope).  Projection rebuilds are the only maintenance path
-- allowed to bypass row guards, as with the lifecycle trigger itself.
CREATE OR REPLACE FUNCTION public.company_run_host_model_binding_immutable()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN NEW;
    END IF;
    IF (OLD.meta -> 'host_model_binding') IS DISTINCT FROM (NEW.meta -> 'host_model_binding')
       OR (OLD.meta -> 'execution_envelope' -> 'host_model_binding')
          IS DISTINCT FROM (NEW.meta -> 'execution_envelope' -> 'host_model_binding') THEN
        RAISE EXCEPTION 'host model binding is immutable for a run; start a new run to change model authority'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS agent_runs_host_model_binding_immutable
    ON public.agent_runs_stored;
CREATE TRIGGER agent_runs_host_model_binding_immutable
    BEFORE UPDATE ON public.agent_runs_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_run_host_model_binding_immutable();
