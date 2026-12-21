-- Query-instance reconciliation certificates. Semantic meaning remains an
-- explicit human attestation in the existing query approval event; these rows
-- bind an exact parameterized calculation to existing reconciliation evidence.

CREATE TABLE public.company_analytics_query_certifications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    query_version_id UUID NOT NULL,
    approval_event_id UUID NOT NULL,
    approval_sequence INTEGER NOT NULL CHECK (approval_sequence > 0),
    source_snapshot_id UUID NOT NULL,
    reconciliation_case_key TEXT NOT NULL,
    reconciliation_sequence BIGINT NOT NULL CHECK (reconciliation_sequence > 0),
    model_digest TEXT NOT NULL CHECK (model_digest ~ '^sha256:[0-9a-f]{64}$'),
    parameters_digest TEXT NOT NULL CHECK (parameters_digest ~ '^sha256:[0-9a-f]{64}$'),
    expected JSONB NOT NULL CHECK (
        jsonb_typeof(expected) = 'object'
        AND expected ? 'rows'
        AND jsonb_typeof(expected->'rows') = 'array'
        AND jsonb_array_length(expected->'rows') BETWEEN 1 AND 500
    ),
    source_evidence_state TEXT NOT NULL CHECK (source_evidence_state IN ('asserted', 'verified')),
    acknowledged_asserted_evidence BOOLEAN NOT NULL DEFAULT false,
    certified_by TEXT NOT NULL CHECK (length(btrim(certified_by)) > 0),
    governance JSONB NOT NULL CHECK (jsonb_typeof(governance) = 'object'),
    note TEXT NOT NULL CHECK (length(btrim(note)) BETWEEN 1 AND 4000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, id),
    UNIQUE (company_id, query_version_id, parameters_digest,
            reconciliation_case_key, reconciliation_sequence),
    CONSTRAINT company_analytics_certification_version_fk
        FOREIGN KEY (company_id, query_version_id)
        REFERENCES public.company_analytics_query_versions(company_id, id),
    CONSTRAINT company_analytics_certification_approval_tenant_fk
        FOREIGN KEY (company_id, approval_event_id)
        REFERENCES public.company_analytics_query_approval_events(company_id, id),
    CONSTRAINT company_analytics_certification_approval_version_fk
        FOREIGN KEY (approval_event_id, query_version_id, approval_sequence)
        REFERENCES public.company_analytics_query_approval_events(id, version_id, sequence),
    CONSTRAINT company_analytics_certification_snapshot_fk
        FOREIGN KEY (company_id, source_snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id),
    CONSTRAINT company_analytics_certification_reconciliation_fk
        FOREIGN KEY (company_id, reconciliation_case_key, reconciliation_sequence)
        REFERENCES public.company_business_reconciliation_events(company_id, case_key, sequence),
    CONSTRAINT company_analytics_certification_asserted_ack_check
        CHECK (source_evidence_state <> 'asserted' OR acknowledged_asserted_evidence)
);

CREATE TABLE public.company_analytics_query_certification_revocations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    certificate_id UUID NOT NULL,
    revoked_by TEXT NOT NULL CHECK (length(btrim(revoked_by)) > 0),
    governance JSONB NOT NULL CHECK (jsonb_typeof(governance) = 'object'),
    note TEXT NOT NULL CHECK (length(btrim(note)) BETWEEN 1 AND 4000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, certificate_id),
    CONSTRAINT company_analytics_certification_revocation_fk
        FOREIGN KEY (company_id, certificate_id)
        REFERENCES public.company_analytics_query_certifications(company_id, id)
);

CREATE FUNCTION public.company_analytics_certification_immutable()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id=OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE='55000';
END
$$;

CREATE TRIGGER company_analytics_certification_immutable
    BEFORE UPDATE OR DELETE ON public.company_analytics_query_certifications
    FOR EACH ROW EXECUTE FUNCTION public.company_analytics_certification_immutable();
CREATE TRIGGER company_analytics_certification_revocation_immutable
    BEFORE UPDATE OR DELETE ON public.company_analytics_query_certification_revocations
    FOR EACH ROW EXECUTE FUNCTION public.company_analytics_certification_immutable();
CREATE TRIGGER company_analytics_certification_human_decider
    BEFORE INSERT ON public.company_analytics_query_certifications
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('certified_by');
CREATE TRIGGER company_analytics_certification_revocation_human_decider
    BEFORE INSERT ON public.company_analytics_query_certification_revocations
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('revoked_by');

ALTER TABLE public.company_analytics_query_certifications ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_analytics_query_certifications FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_analytics_query_certification_revocations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_analytics_query_certification_revocations FORCE ROW LEVEL SECURITY;
CREATE POLICY company_analytics_certification_tenant ON public.company_analytics_query_certifications
    USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
CREATE POLICY company_analytics_certification_revocation_tenant ON public.company_analytics_query_certification_revocations
    USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());

ALTER TABLE public.company_analytics_query_execution_receipts
    ADD COLUMN certificate_id UUID,
    ADD CONSTRAINT company_analytics_execution_certificate_fk
        FOREIGN KEY (company_id, certificate_id)
        REFERENCES public.company_analytics_query_certifications(company_id, id);

-- This is a binding/current-authority backstop, not a second decimal evaluator.
-- HTTP owns human authority, source evidence validation, policy checks and the
-- lossless comparison. Existing receipt guards still enforce current approval.
CREATE FUNCTION public.company_analytics_execution_certificate_guard()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER
SET search_path = pg_catalog, public AS $$
DECLARE
    certificate public.company_analytics_query_certifications%ROWTYPE;
    reconciliation_head RECORD;
BEGIN
    IF NEW.certificate_id IS NULL THEN
        RETURN NEW;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text, 7046029254386353131));
    SELECT * INTO certificate FROM public.company_analytics_query_certifications
     WHERE company_id=NEW.company_id AND id=NEW.certificate_id;
    IF NOT FOUND OR certificate.query_version_id IS DISTINCT FROM NEW.query_version_id
       OR certificate.approval_event_id IS DISTINCT FROM NEW.approval_event_id
       OR certificate.approval_sequence IS DISTINCT FROM NEW.approval_sequence
       OR certificate.parameters_digest IS DISTINCT FROM NEW.parameters_digest THEN
        RAISE EXCEPTION 'analytics certificate does not bind this query execution'
            USING ERRCODE='23514';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_analytics_query_certification_revocations
         WHERE company_id=NEW.company_id AND certificate_id=NEW.certificate_id
    ) THEN
        RAISE EXCEPTION 'analytics certificate is deprecated' USING ERRCODE='23514';
    END IF;
    SELECT sequence,event_kind INTO reconciliation_head
      FROM public.company_business_reconciliation_events
     WHERE company_id=NEW.company_id AND case_key=certificate.reconciliation_case_key
     ORDER BY sequence DESC LIMIT 1;
    IF NOT FOUND OR reconciliation_head.sequence<>certificate.reconciliation_sequence
       OR reconciliation_head.event_kind<>'resolved' THEN
        RAISE EXCEPTION 'analytics certificate reconciliation is no longer current'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER company_analytics_execution_certificate_guard
    BEFORE INSERT ON public.company_analytics_query_execution_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_analytics_execution_certificate_guard();

REVOKE ALL ON public.company_analytics_query_certifications,
    public.company_analytics_query_certification_revocations FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT ON public.company_analytics_query_certifications,
            public.company_analytics_query_certification_revocations TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_analytics_query_certifications,
            public.company_analytics_query_certification_revocations TO hsm_company_readonly;
    END IF;
END $$;

COMMENT ON TABLE public.company_analytics_query_certifications IS
    'Immutable human attestations for an exact query/model/parameter/source reconciliation; not general ontology certification or server verification of asserted source bytes.';
COMMENT ON TABLE public.company_analytics_query_certification_revocations IS
    'Append-only certificate deprecation; revoked certificate identities never revive.';
