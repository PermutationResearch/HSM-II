-- Exact document bytes retained with an immutable source snapshot. This proves
-- byte integrity only; the snapshot's business projection remains asserted.
CREATE TABLE public.company_business_retained_documents (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    snapshot_id UUID NOT NULL,
    document_id TEXT NOT NULL CHECK (
        octet_length(document_id) BETWEEN 1 AND 160 AND document_id = btrim(document_id)
    ),
    content BYTEA NOT NULL CHECK (octet_length(content) BETWEEN 1 AND 2097152),
    content_digest TEXT GENERATED ALWAYS AS (
        'sha256:' || encode(sha256(content), 'hex')
    ) STORED NOT NULL,
    byte_length INTEGER GENERATED ALWAYS AS (octet_length(content)) STORED NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, snapshot_id, document_id),
    CONSTRAINT company_business_retained_document_snapshot_tenant_fk
        FOREIGN KEY (company_id, snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE CASCADE
);

CREATE FUNCTION public.company_business_retained_document_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF public.company_erasure_cascade_permits(OLD.company_id) THEN
            RETURN OLD;
        END IF;
    END IF;
    RAISE EXCEPTION 'retained document bytes and their generated integrity metadata are immutable'
        USING ERRCODE = '55000';
END;
$$;

CREATE TRIGGER company_business_retained_documents_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_retained_documents
    FOR EACH ROW EXECUTE FUNCTION public.company_business_retained_document_forbid_mutation();

ALTER TABLE public.company_business_retained_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_retained_documents FORCE ROW LEVEL SECURITY;
CREATE POLICY company_business_retained_documents_tenant_isolation
    ON public.company_business_retained_documents
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON public.company_business_retained_documents FROM PUBLIC;
REVOKE ALL ON public.company_business_retained_documents FROM hsm_company_runtime, hsm_company_readonly;
GRANT SELECT, INSERT ON public.company_business_retained_documents TO hsm_company_runtime;
GRANT SELECT (company_id, id, snapshot_id, document_id, content_digest, byte_length, created_at)
    ON public.company_business_retained_documents TO hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_business_retained_document_forbid_mutation() FROM PUBLIC;

COMMENT ON TABLE public.company_business_retained_documents IS
    'Immutable exact bytes with database-generated SHA-256 and length; retained with the source snapshot until authorized company erasure. No artifacts-retention cutoff is implied.';
COMMENT ON COLUMN public.company_business_retained_documents.content IS
    'Private ingestion bytes. Read-only analytics receives generated metadata only, never this column.';
