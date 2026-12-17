-- Company Surface Runtime v0: durable, tenant-bound semantic documents.
-- A Surface is a projection linked to a run, not an approval or action ledger.

CREATE TABLE public.company_surface_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    task_id UUID,
    owner TEXT NOT NULL CHECK (length(owner) BETWEEN 1 AND 256),
    provenance_kind TEXT NOT NULL CHECK (provenance_kind IN ('agent', 'runtime', 'extension')),
    source_id TEXT NOT NULL CHECK (length(source_id) BETWEEN 1 AND 256),
    lifecycle TEXT NOT NULL DEFAULT 'active'
        CHECK (lifecycle IN ('active', 'waiting', 'completed', 'archived')),
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0),
    content JSONB NOT NULL CHECK (content->>'schema' = 'hsm.company_os.surface.v0'),
    content_sha256 TEXT NOT NULL CHECK (content_sha256 ~ '^[0-9a-f]{64}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_surface_documents_company_id_id_uq UNIQUE (company_id, id),
    CONSTRAINT company_surface_documents_run_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_surface_documents_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks(company_id, id) ON DELETE RESTRICT
);

CREATE INDEX company_surface_documents_run_idx
    ON public.company_surface_documents(company_id, run_id, updated_at DESC);
CREATE INDEX company_surface_documents_list_idx
    ON public.company_surface_documents(company_id, updated_at DESC, id DESC);

CREATE TABLE public.company_surface_events (
    cursor BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    company_id UUID NOT NULL,
    surface_id UUID NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    event_type TEXT NOT NULL CHECK (event_type IN ('published', 'surface.action', 'surface.change', 'surface.submit')),
    actor TEXT NOT NULL CHECK (length(actor) BETWEEN 1 AND 256),
    idempotency_key TEXT NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 128),
    request_sha256 TEXT NOT NULL CHECK (request_sha256 ~ '^[0-9a-f]{64}$'),
    content JSONB NOT NULL,
    input JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_surface_events_document_fk
        FOREIGN KEY (company_id, surface_id)
        REFERENCES public.company_surface_documents(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_surface_events_revision_uq UNIQUE(company_id, surface_id, revision),
    CONSTRAINT company_surface_events_idempotency_uq UNIQUE(company_id, actor, idempotency_key)
);

CREATE INDEX company_surface_events_stream_idx
    ON public.company_surface_events(company_id, cursor);
CREATE INDEX company_surface_events_document_idx
    ON public.company_surface_events(company_id, surface_id, revision);

CREATE OR REPLACE FUNCTION public.company_surface_events_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_surface_events are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_surface_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_surface_events
    FOR EACH ROW EXECUTE FUNCTION public.company_surface_events_forbid_mutation();

ALTER TABLE public.company_surface_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_documents FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_documents_tenant_isolation
    ON public.company_surface_documents
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.company_surface_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_events FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_events_tenant_isolation
    ON public.company_surface_events
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_surface_documents, public.company_surface_events FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_surface_documents TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_surface_events TO hsm_company_runtime;
        GRANT USAGE, SELECT ON SEQUENCE public.company_surface_events_cursor_seq TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_surface_documents, public.company_surface_events TO hsm_company_readonly;
    END IF;
END
$$;
