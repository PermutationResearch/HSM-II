-- Opt-in tenant-owned web sources with bounded refresh cadence.
CREATE TABLE public.company_memory_source_watches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    source_uri TEXT NOT NULL,
    title TEXT,
    tags TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    refresh_interval_seconds INTEGER NOT NULL DEFAULT 86400,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    next_refresh_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_checked_at TIMESTAMPTZ,
    last_refreshed_at TIMESTAMPTZ,
    latest_artifact_id UUID REFERENCES public.memory_artifacts(id) ON DELETE SET NULL,
    latest_checksum TEXT,
    last_error TEXT,
    created_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_memory_source_watches_interval_chk
        CHECK (refresh_interval_seconds BETWEEN 3600 AND 2592000),
    CONSTRAINT company_memory_source_watches_uri_chk
        CHECK (char_length(btrim(source_uri)) BETWEEN 1 AND 4096),
    CONSTRAINT company_memory_source_watches_checksum_chk
        CHECK (latest_checksum IS NULL OR latest_checksum ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_memory_source_watches_creator_chk
        CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 256),
    UNIQUE (company_id, source_uri)
);

CREATE INDEX company_memory_source_watches_due_idx
    ON public.company_memory_source_watches(company_id, next_refresh_at, id)
    WHERE enabled;

ALTER TABLE public.company_memory_source_watches ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_memory_source_watches FORCE ROW LEVEL SECURITY;

CREATE POLICY company_memory_source_watches_tenant_isolation
    ON public.company_memory_source_watches
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_memory_source_watches FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_memory_source_watches TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_memory_source_watches TO hsm_company_readonly;
    END IF;
END $$;
