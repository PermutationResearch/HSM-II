-- Actor-owned bounded draft values use the existing governed Surface input seam.
CREATE TABLE public.company_surface_input_state (
    company_id UUID NOT NULL,
    surface_id UUID NOT NULL,
    actor TEXT NOT NULL CHECK (length(actor) BETWEEN 1 AND 256),
    node_key TEXT NOT NULL CHECK (length(node_key) BETWEEN 1 AND 64),
    input TEXT NOT NULL CHECK (octet_length(input) <= 4096),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, surface_id, actor, node_key),
    FOREIGN KEY (company_id, surface_id)
        REFERENCES public.company_surface_documents(company_id, id) ON DELETE CASCADE
);
ALTER TABLE public.company_surface_input_state ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_input_state FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_input_state_tenant_isolation
    ON public.company_surface_input_state
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.company_surface_input_state FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_surface_input_state TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_surface_input_state TO hsm_company_readonly;
    END IF;
END
$$;
