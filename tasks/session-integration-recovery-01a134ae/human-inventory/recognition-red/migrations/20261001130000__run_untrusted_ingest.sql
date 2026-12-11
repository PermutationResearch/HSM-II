-- Run-scoped untrusted-input ledger, and token identity in the human-decider
-- classification.
--
-- 1. company_run_untrusted_ingest records, once per (run, kind, ref), that a
--    governed run read content it does not control: a web extract, an MCP
--    result, an email body, a detached process's output, a connector result.
--    Approval producers read it to mark a request "untrusted input" for the
--    person deciding, to refuse a grant decided before the run read such
--    content, and to route mutating actions of a tainted run to a human.
--    Rows are evidence: append-only, deleted only when the company is erased
--    (the trigger-depth idiom of 20260730090000).
--
-- 2. company_principal_is_model_driven (20261001100000) classified a decider
--    by agent name and binding label only. A principal token authenticates
--    as free text that need not equal the agent's current name, so a token
--    bound to a model-backed agent (or to a runtime binding) could decide
--    under another name. The classification now also follows the token:
--    an active token is model-driven when it is bound to an agent binding,
--    or bound to a company agent that is missing or adapter-backed. Human
--    membership tokens ('human-membership:<uuid>') stay human. The Rust
--    twin is agent_oversight::principal_is_model_driven_tx; both must agree.

CREATE TABLE public.company_run_untrusted_ingest (
    company_id    UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id        UUID NOT NULL,
    source_kind   TEXT NOT NULL
        CHECK (source_kind IN ('web_extract', 'mcp_result', 'email_body',
                               'detached_output', 'connector_result')),
    source_ref    TEXT NOT NULL
        CHECK (length(source_ref) <= 256 AND btrim(source_ref) <> ''),
    tool_name     TEXT CHECK (tool_name IS NULL OR length(tool_name) <= 256),
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, run_id, source_kind, source_ref)
);

CREATE INDEX company_run_untrusted_ingest_run_idx
    ON public.company_run_untrusted_ingest (company_id, run_id, first_seen_at);

COMMENT ON TABLE public.company_run_untrusted_ingest IS
    'Append-only: which untrusted content a governed run read, first seen when. Approval producers mark, refuse stale grants for, and route to a human the actions of a run listed here.';

CREATE OR REPLACE FUNCTION public.company_run_untrusted_ingest_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_run_untrusted_ingest is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_run_untrusted_ingest_append_only
    BEFORE UPDATE OR DELETE ON public.company_run_untrusted_ingest
    FOR EACH ROW EXECUTE FUNCTION public.company_run_untrusted_ingest_forbid_mutation();

ALTER TABLE public.company_run_untrusted_ingest ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_run_untrusted_ingest FORCE ROW LEVEL SECURITY;
CREATE POLICY company_run_untrusted_ingest_tenant_isolation
    ON public.company_run_untrusted_ingest
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.company_run_untrusted_ingest FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_run_untrusted_ingest TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_run_untrusted_ingest TO hsm_company_readonly;
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_is_model_driven(
    p_company_id UUID,
    p_principal TEXT
) RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT btrim(p_principal) LIKE 'run:%'
        OR EXISTS (
            SELECT 1 FROM public.company_agents AS agent
             WHERE agent.company_id = p_company_id
               AND agent.name = btrim(p_principal)
               AND agent.adapter_type IS NOT NULL)
        OR EXISTS (
            SELECT 1 FROM public.agent_bindings AS binding
             WHERE binding.company_id = p_company_id
               AND binding.label = btrim(p_principal))
        OR EXISTS (
            SELECT 1 FROM public.company_principal_tokens AS token
              LEFT JOIN public.company_agents AS agent
                ON agent.company_id = token.company_id
               AND agent.id = token.principal_id
             WHERE token.company_id = p_company_id
               AND token.principal = btrim(p_principal)
               AND token.status = 'active'
               AND (token.principal_kind = 'agent_binding'
                    OR (token.principal_kind = 'company_agent'
                        AND (agent.id IS NULL OR agent.adapter_type IS NOT NULL))))
$$;

REVOKE ALL ON FUNCTION public.company_principal_is_model_driven(UUID, TEXT) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_principal_is_model_driven(UUID, TEXT)
            TO hsm_company_runtime;
    END IF;
END
$$;
