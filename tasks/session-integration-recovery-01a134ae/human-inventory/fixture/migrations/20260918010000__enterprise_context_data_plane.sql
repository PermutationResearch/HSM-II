-- Enterprise-context data plane: immutable source snapshots, lineage, semantic
-- definitions, reconciliations, and purpose-scoped data-use policies.
--
-- These tables do not replace SAP, an ERP, or any other system of record. They
-- preserve the evidence and governed meaning Company OS needs to reason about
-- data that arrived from those systems.

ALTER TABLE public.company_business_sources
    ADD CONSTRAINT company_business_sources_company_id_id_key UNIQUE (company_id, id);

ALTER TABLE public.company_data_sync_runs
    ADD CONSTRAINT company_data_sync_runs_company_id_id_key UNIQUE (company_id, id);

CREATE TABLE public.company_business_source_snapshots (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    source_id UUID NOT NULL,
    snapshot_key TEXT NOT NULL CHECK (
        snapshot_key = btrim(snapshot_key)
        AND char_length(snapshot_key) BETWEEN 1 AND 240
    ),
    content_digest TEXT NOT NULL CHECK (
        char_length(content_digest) = 71
        AND content_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    schema_version TEXT NOT NULL DEFAULT 'unknown' CHECK (char_length(btrim(schema_version)) > 0),
    classification TEXT NOT NULL DEFAULT 'internal'
        CHECK (classification IN ('public', 'internal', 'confidential', 'restricted')),
    captured_at TIMESTAMPTZ NOT NULL,
    record_counts JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(record_counts) = 'object'),
    manifest JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(manifest) = 'object'),
    -- 'asserted': the caller supplied the digest, counts, and manifest as a
    -- claim. 'verified': the server matched content_digest against the
    -- server-computed digest of a retained object-store artifact
    -- (company_blob_artifacts.metadata->>'content_digest') inside the same
    -- tenant transaction. This migration reserves 'verified' for that future
    -- server-side verifier; current HTTP writes remain asserted evidence.
    evidence_state TEXT NOT NULL DEFAULT 'asserted'
        CHECK (evidence_state IN ('asserted', 'verified')),
    evidence_artifact_id UUID,
    evidence_byte_size INTEGER CHECK (evidence_byte_size IS NULL OR evidence_byte_size >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, source_id, snapshot_key),
    CONSTRAINT company_business_source_snapshot_source_tenant_fk
        FOREIGN KEY (company_id, source_id)
        REFERENCES public.company_business_sources(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_business_source_snapshot_evidence_artifact_tenant_fk
        FOREIGN KEY (evidence_artifact_id, company_id)
        REFERENCES public.company_blob_artifacts(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_business_source_snapshot_evidence_state_ck CHECK (
        (evidence_state = 'verified') = (evidence_artifact_id IS NOT NULL)
    )
);

CREATE INDEX company_business_source_snapshots_lookup_idx
    ON public.company_business_source_snapshots(company_id, source_id, captured_at DESC);

ALTER TABLE public.company_data_sync_runs
    ADD COLUMN source_snapshot_id UUID;

ALTER TABLE public.company_data_sync_runs
    ADD CONSTRAINT company_data_sync_runs_snapshot_tenant_fk
    FOREIGN KEY (company_id, source_snapshot_id)
    REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE RESTRICT;

CREATE TABLE public.company_business_lineage_records (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    source_snapshot_id UUID NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN (
        'customer', 'product', 'supplier', 'order', 'ticket', 'invoice', 'inventory',
        'gl_account', 'gl_entry', 'metric', 'analysis'
    )),
    target_key TEXT NOT NULL CHECK (char_length(btrim(target_key)) BETWEEN 1 AND 240),
    transform_ref TEXT NOT NULL CHECK (char_length(btrim(transform_ref)) BETWEEN 1 AND 500),
    output_digest TEXT NOT NULL CHECK (
        char_length(output_digest) = 71
        AND output_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    quality_state TEXT NOT NULL DEFAULT 'unknown'
        CHECK (quality_state IN ('unknown', 'pass', 'warn', 'fail')),
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(metadata) = 'object'),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    CONSTRAINT company_business_lineage_snapshot_tenant_fk
        FOREIGN KEY (company_id, source_snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE RESTRICT
);

CREATE INDEX company_business_lineage_records_target_idx
    ON public.company_business_lineage_records(company_id, target_kind, target_key, recorded_at DESC);

CREATE TABLE public.company_business_entity_mappings (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    source_snapshot_id UUID NOT NULL,
    entity_kind TEXT NOT NULL CHECK (entity_kind IN (
        'customer', 'product', 'supplier', 'order', 'ticket', 'invoice', 'inventory',
        'gl_account', 'gl_entry'
    )),
    canonical_key TEXT NOT NULL CHECK (char_length(btrim(canonical_key)) BETWEEN 1 AND 240),
    source_key TEXT NOT NULL CHECK (char_length(btrim(source_key)) BETWEEN 1 AND 240),
    confidence DOUBLE PRECISION NOT NULL DEFAULT 1.0 CHECK (confidence >= 0 AND confidence <= 1),
    mapping_basis TEXT NOT NULL CHECK (char_length(btrim(mapping_basis)) BETWEEN 1 AND 1000),
    supersedes_mapping_id UUID,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    CONSTRAINT company_business_entity_mapping_snapshot_tenant_fk
        FOREIGN KEY (company_id, source_snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_business_entity_mapping_supersedes_tenant_fk
        FOREIGN KEY (company_id, supersedes_mapping_id)
        REFERENCES public.company_business_entity_mappings(company_id, id) ON DELETE RESTRICT
);

CREATE INDEX company_business_entity_mappings_lookup_idx
    ON public.company_business_entity_mappings(company_id, entity_kind, canonical_key, recorded_at DESC);

CREATE TABLE public.company_metric_definition_versions (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    metric_key TEXT NOT NULL CHECK (metric_key ~ '^[a-z][a-z0-9_]{0,119}$'),
    version INTEGER NOT NULL CHECK (version > 0),
    title TEXT NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 240),
    expression TEXT NOT NULL CHECK (char_length(btrim(expression)) BETWEEN 1 AND 8000),
    unit TEXT NOT NULL CHECK (char_length(btrim(unit)) BETWEEN 1 AND 80),
    dimensions JSONB NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(dimensions) = 'array'),
    rules JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(rules) = 'object'),
    owner TEXT NOT NULL CHECK (char_length(btrim(owner)) BETWEEN 1 AND 240),
    source_snapshot_id UUID,
    effective_from TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, metric_key, version),
    CONSTRAINT company_metric_definition_snapshot_tenant_fk
        FOREIGN KEY (company_id, source_snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE RESTRICT
);

CREATE TABLE public.company_metric_definition_heads (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    metric_key TEXT NOT NULL CHECK (metric_key ~ '^[a-z][a-z0-9_]{0,119}$'),
    definition_id UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, metric_key),
    CONSTRAINT company_metric_definition_head_tenant_fk
        FOREIGN KEY (company_id, definition_id)
        REFERENCES public.company_metric_definition_versions(company_id, id) ON DELETE RESTRICT
);

CREATE TABLE public.company_business_reconciliation_events (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    case_key TEXT NOT NULL CHECK (char_length(btrim(case_key)) BETWEEN 1 AND 240),
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    event_kind TEXT NOT NULL CHECK (event_kind IN ('opened', 'evidence_recorded', 'resolved', 'waived')),
    source_snapshot_id UUID NOT NULL,
    expected JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(expected) = 'object'),
    observed JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(observed) = 'object'),
    evidence JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(evidence) = 'object'),
    rationale TEXT,
    recorded_by TEXT NOT NULL CHECK (char_length(btrim(recorded_by)) BETWEEN 1 AND 240),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, case_key, sequence),
    CONSTRAINT company_business_reconciliation_snapshot_tenant_fk
        FOREIGN KEY (company_id, source_snapshot_id)
        REFERENCES public.company_business_source_snapshots(company_id, id) ON DELETE RESTRICT
);

CREATE INDEX company_business_reconciliation_events_recent_idx
    ON public.company_business_reconciliation_events(company_id, recorded_at DESC);

CREATE TABLE public.company_business_data_policy_versions (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN (
        'customer', 'product', 'supplier', 'order', 'ticket', 'invoice', 'inventory',
        'gl_account', 'gl_entry', 'metric', 'analysis'
    )),
    -- Purposes are the closed data-use catalog enforced by enterprise_context.rs
    -- ('operations', 'validation', 'scenario_analysis', 'external_report') or
    -- '*' for every purpose. The catalog is application-owned so a new purpose
    -- ships with the governance scope that admits it.
    purpose TEXT NOT NULL CHECK (
        purpose IN ('*', 'operations', 'validation', 'scenario_analysis', 'external_report')
    ),
    effect TEXT NOT NULL CHECK (effect IN ('allow', 'deny')),
    owner TEXT NOT NULL CHECK (char_length(btrim(owner)) BETWEEN 1 AND 240),
    rationale TEXT NOT NULL CHECK (char_length(btrim(rationale)) BETWEEN 1 AND 1000),
    version INTEGER NOT NULL CHECK (version > 0),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, scope_kind, purpose, version)
);

CREATE TABLE public.company_business_data_policy_heads (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    scope_kind TEXT NOT NULL,
    purpose TEXT NOT NULL,
    policy_id UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, scope_kind, purpose),
    CONSTRAINT company_business_data_policy_head_tenant_fk
        FOREIGN KEY (company_id, policy_id)
        REFERENCES public.company_business_data_policy_versions(company_id, id) ON DELETE RESTRICT
);

CREATE OR REPLACE FUNCTION public.company_enterprise_context_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only; attempted %', TG_TABLE_NAME, TG_OP
        USING ERRCODE = '55000';
END;
$$;

CREATE OR REPLACE FUNCTION public.company_metric_definition_head_validate()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_metric_definition_versions definition
         WHERE definition.company_id = NEW.company_id
           AND definition.id = NEW.definition_id
           AND definition.metric_key = NEW.metric_key
    ) THEN
        RAISE EXCEPTION 'metric definition head must reference the same company and metric key'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_business_data_policy_head_validate()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_business_data_policy_versions policy
         WHERE policy.company_id = NEW.company_id
           AND policy.id = NEW.policy_id
           AND policy.scope_kind = NEW.scope_kind
           AND policy.purpose = NEW.purpose
    ) THEN
        RAISE EXCEPTION 'business data policy head must reference the same company, scope, and purpose'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_business_source_snapshots_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_source_snapshots
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_business_lineage_records_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_lineage_records
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_business_entity_mappings_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_entity_mappings
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_metric_definition_versions_append_only
    BEFORE UPDATE OR DELETE ON public.company_metric_definition_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_business_reconciliation_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_reconciliation_events
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_business_data_policy_versions_append_only
    BEFORE UPDATE OR DELETE ON public.company_business_data_policy_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_enterprise_context_forbid_mutation();
CREATE TRIGGER company_metric_definition_heads_validate
    BEFORE INSERT OR UPDATE ON public.company_metric_definition_heads
    FOR EACH ROW EXECUTE FUNCTION public.company_metric_definition_head_validate();
CREATE TRIGGER company_business_data_policy_heads_validate
    BEFORE INSERT OR UPDATE ON public.company_business_data_policy_heads
    FOR EACH ROW EXECUTE FUNCTION public.company_business_data_policy_head_validate();

ALTER TABLE public.company_business_source_snapshots ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_source_snapshots FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_lineage_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_lineage_records FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_entity_mappings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_entity_mappings FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_metric_definition_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_metric_definition_versions FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_metric_definition_heads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_metric_definition_heads FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_reconciliation_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_reconciliation_events FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_data_policy_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_data_policy_versions FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_data_policy_heads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_business_data_policy_heads FORCE ROW LEVEL SECURITY;

CREATE POLICY company_business_source_snapshots_tenant_isolation ON public.company_business_source_snapshots
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_business_lineage_records_tenant_isolation ON public.company_business_lineage_records
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_business_entity_mappings_tenant_isolation ON public.company_business_entity_mappings
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_metric_definition_versions_tenant_isolation ON public.company_metric_definition_versions
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_metric_definition_heads_tenant_isolation ON public.company_metric_definition_heads
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_business_reconciliation_events_tenant_isolation ON public.company_business_reconciliation_events
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_business_data_policy_versions_tenant_isolation ON public.company_business_data_policy_versions
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_business_data_policy_heads_tenant_isolation ON public.company_business_data_policy_heads
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON
            public.company_business_source_snapshots,
            public.company_business_lineage_records,
            public.company_business_entity_mappings,
            public.company_metric_definition_versions,
            public.company_business_reconciliation_events,
            public.company_business_data_policy_versions
        TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON
            public.company_metric_definition_heads,
            public.company_business_data_policy_heads
        TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON
            public.company_business_source_snapshots,
            public.company_business_lineage_records,
            public.company_business_entity_mappings,
            public.company_metric_definition_versions,
            public.company_metric_definition_heads,
            public.company_business_reconciliation_events,
            public.company_business_data_policy_versions,
            public.company_business_data_policy_heads
        TO hsm_company_readonly;
    END IF;
END;
$$;
