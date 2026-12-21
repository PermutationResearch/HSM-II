-- Company OS web search gateway (src/company_os/web_search_gateway.rs).
--
-- Evidence: one immutable row per distinct result set a company received,
-- addressed by the SHA-256 of (normalized query, provider, hits). Decision
-- episodes and receipts reference it as `web_search_evidence:<id>`.
-- Cache: the current answer for an exact (normalized query, limit, freshness)
-- key, with an expiry set from the freshness class. Both are company-scoped.

CREATE TABLE public.company_web_search_evidence (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id TEXT NOT NULL CHECK (id ~ '^[0-9a-f]{64}$'),
    query TEXT NOT NULL CHECK (length(btrim(query)) BETWEEN 1 AND 500),
    provider TEXT NOT NULL CHECK (provider ~ '^[a-z][a-z0-9_]{0,31}$'),
    hits JSONB NOT NULL CHECK (jsonb_typeof(hits) = 'array' AND jsonb_array_length(hits) > 0),
    first_retrieved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id)
);

CREATE TABLE public.company_web_search_cache (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    cache_key TEXT NOT NULL CHECK (cache_key ~ '^[0-9a-f]{64}$'),
    evidence_id TEXT NOT NULL,
    freshness TEXT NOT NULL CHECK (freshness IN ('news', 'stable')),
    expires_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, cache_key),
    CONSTRAINT company_web_search_cache_evidence_fk
        FOREIGN KEY (company_id, evidence_id)
        REFERENCES public.company_web_search_evidence(company_id, id) ON DELETE CASCADE
);
CREATE INDEX company_web_search_cache_evidence_idx
    ON public.company_web_search_cache(company_id, evidence_id);

CREATE FUNCTION public.company_web_search_evidence_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF public.company_erasure_cascade_permits(OLD.company_id) THEN
            RETURN OLD;
        END IF;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = '55000';
END;
$$;
REVOKE ALL ON FUNCTION public.company_web_search_evidence_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_web_search_evidence_append_only
    BEFORE UPDATE OR DELETE ON public.company_web_search_evidence
    FOR EACH ROW EXECUTE FUNCTION public.company_web_search_evidence_forbid_mutation();

ALTER TABLE public.company_web_search_evidence ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_web_search_evidence FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_web_search_cache ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_web_search_cache FORCE ROW LEVEL SECURITY;
CREATE POLICY company_web_search_evidence_tenant_isolation
    ON public.company_web_search_evidence
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_web_search_cache_tenant_isolation
    ON public.company_web_search_cache
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_web_search_evidence, public.company_web_search_cache
    FROM PUBLIC, hsm_company_runtime, hsm_company_readonly;
GRANT SELECT, INSERT ON public.company_web_search_evidence TO hsm_company_runtime;
GRANT SELECT, INSERT, UPDATE ON public.company_web_search_cache TO hsm_company_runtime;
GRANT SELECT ON public.company_web_search_evidence, public.company_web_search_cache
    TO hsm_company_readonly;

COMMENT ON TABLE public.company_web_search_evidence IS
    'Immutable web search result sets a company received; referenced as web_search_evidence:<id>.';
COMMENT ON TABLE public.company_web_search_cache IS
    'Exact-match web search cache per company; expiry comes from the freshness class (news or stable).';
