-- Analyzer-authoritative diagnostic snapshots and their disposable lifecycle projection.

CREATE TABLE public.company_diagnostic_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    task_id UUID,
    agent_run_id UUID,
    producer TEXT NOT NULL,
    producer_version TEXT,
    package TEXT NOT NULL DEFAULT '',
    workspace_ref TEXT NOT NULL,
    source_revision TEXT NOT NULL,
    source_digest TEXT NOT NULL,
    receipt_ref TEXT,
    raw_output_ref TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    finding_count INTEGER NOT NULL,
    observed_at TIMESTAMPTZ NOT NULL,
    ingested_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_diagnostic_runs_company_id_id_uq UNIQUE(company_id,id),
    CONSTRAINT company_diagnostic_runs_idempotency_uq UNIQUE(company_id,idempotency_key),
    CONSTRAINT company_diagnostic_runs_task_fk FOREIGN KEY(company_id,task_id)
        REFERENCES public.tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_diagnostic_runs_agent_run_fk FOREIGN KEY(company_id,agent_run_id)
        REFERENCES public.agent_runs_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_diagnostic_runs_producer_chk CHECK (
        producer ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]{0,95}$'
    ),
    CONSTRAINT company_diagnostic_runs_bounds_chk CHECK (
        char_length(coalesce(producer_version,''))<=128
        AND char_length(package)<=256
        AND char_length(workspace_ref) BETWEEN 1 AND 512
        AND char_length(source_revision) BETWEEN 1 AND 256
        AND char_length(coalesce(receipt_ref,''))<=1024
        AND char_length(coalesce(raw_output_ref,''))<=1024
        AND char_length(idempotency_key) BETWEEN 1 AND 256
        AND char_length(ingested_by) BETWEEN 1 AND 200
        AND finding_count BETWEEN 0 AND 5000
    ),
    CONSTRAINT company_diagnostic_runs_digest_chk CHECK (
        source_digest ~ '^sha256:[0-9a-f]{64}$'
        AND request_digest ~ '^sha256:[0-9a-f]{64}$'
    )
);

CREATE INDEX company_diagnostic_runs_scope_idx
    ON public.company_diagnostic_runs(company_id,producer,package,workspace_ref,observed_at DESC,id DESC);
CREATE INDEX company_diagnostic_runs_task_idx
    ON public.company_diagnostic_runs(company_id,task_id,observed_at DESC)
    WHERE task_id IS NOT NULL;

CREATE TABLE public.company_diagnostic_findings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    diagnostic_run_id UUID NOT NULL,
    fingerprint TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    severity TEXT NOT NULL,
    message TEXT NOT NULL,
    path TEXT NOT NULL,
    artifact_digest TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    start_column INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    end_column INTEGER NOT NULL,
    related_spans JSONB NOT NULL DEFAULT '[]'::jsonb,
    help JSONB NOT NULL DEFAULT '[]'::jsonb,
    code_frame JSONB,
    root_cause_key TEXT,
    root_cause_label TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_diagnostic_findings_company_id_id_uq UNIQUE(company_id,id),
    CONSTRAINT company_diagnostic_findings_run_fk FOREIGN KEY(company_id,diagnostic_run_id)
        REFERENCES public.company_diagnostic_runs(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_diagnostic_findings_run_fingerprint_uq UNIQUE(diagnostic_run_id,fingerprint),
    CONSTRAINT company_diagnostic_findings_fingerprint_chk CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_diagnostic_findings_digest_chk CHECK (artifact_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_diagnostic_findings_severity_chk CHECK (severity IN ('error','warning','info','note')),
    CONSTRAINT company_diagnostic_findings_position_chk CHECK (
        start_line>0 AND start_column>0 AND end_line>0 AND end_column>0
        AND (end_line>start_line OR (end_line=start_line AND end_column>=start_column))
    ),
    CONSTRAINT company_diagnostic_findings_bounds_chk CHECK (
        char_length(rule_id) BETWEEN 1 AND 160
        AND char_length(message) BETWEEN 1 AND 4000
        AND char_length(path) BETWEEN 1 AND 1024
        AND char_length(coalesce(root_cause_key,''))<=160
        AND char_length(coalesce(root_cause_label,''))<=240
        AND char_length(related_spans::text)<=32768
        AND char_length(help::text)<=16384
        AND char_length(coalesce(code_frame::text,''))<=32768
    ),
    CONSTRAINT company_diagnostic_findings_json_chk CHECK (
        jsonb_typeof(related_spans)='array' AND jsonb_array_length(related_spans)<=16
        AND jsonb_typeof(help)='array' AND jsonb_array_length(help)<=8
        AND (code_frame IS NULL OR jsonb_typeof(code_frame)='object')
    ),
    CONSTRAINT company_diagnostic_findings_root_cause_chk CHECK (
        (root_cause_key IS NULL)=(root_cause_label IS NULL)
    )
);

CREATE INDEX company_diagnostic_findings_run_idx
    ON public.company_diagnostic_findings(company_id,diagnostic_run_id,severity,path,start_line);

CREATE TABLE public.company_diagnostic_annotations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    diagnostic_finding_id UUID NOT NULL,
    authority TEXT NOT NULL,
    explanation TEXT NOT NULL,
    proposed_patch_ref TEXT,
    evidence_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
    annotated_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_diagnostic_annotations_finding_fk FOREIGN KEY(company_id,diagnostic_finding_id)
        REFERENCES public.company_diagnostic_findings(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_diagnostic_annotations_authority_chk CHECK (authority='inferred'),
    CONSTRAINT company_diagnostic_annotations_bounds_chk CHECK (
        char_length(explanation) BETWEEN 1 AND 4000
        AND char_length(coalesce(proposed_patch_ref,''))<=1024
        AND char_length(annotated_by) BETWEEN 1 AND 200
        AND char_length(evidence_refs::text)<=16384
    ),
    CONSTRAINT company_diagnostic_annotations_evidence_chk CHECK (
        jsonb_typeof(evidence_refs)='array' AND jsonb_array_length(evidence_refs)<=16
    )
);

CREATE INDEX company_diagnostic_annotations_latest_idx
    ON public.company_diagnostic_annotations(company_id,diagnostic_finding_id,created_at DESC,id DESC);

-- Mutable read model. Immutable analyzer observations remain in the two tables above.
CREATE TABLE public.company_diagnostic_issues (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    producer TEXT NOT NULL,
    package TEXT NOT NULL,
    workspace_ref TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    status TEXT NOT NULL,
    first_seen_run_id UUID NOT NULL,
    last_seen_run_id UUID NOT NULL,
    fixed_in_run_id UUID,
    occurrence_count INTEGER NOT NULL DEFAULT 1,
    first_seen_at TIMESTAMPTZ NOT NULL,
    last_seen_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_diagnostic_issues_scope_uq UNIQUE(company_id,producer,package,workspace_ref,fingerprint),
    CONSTRAINT company_diagnostic_issues_first_run_fk FOREIGN KEY(company_id,first_seen_run_id)
        REFERENCES public.company_diagnostic_runs(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_diagnostic_issues_last_run_fk FOREIGN KEY(company_id,last_seen_run_id)
        REFERENCES public.company_diagnostic_runs(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_diagnostic_issues_fixed_run_fk FOREIGN KEY(company_id,fixed_in_run_id)
        REFERENCES public.company_diagnostic_runs(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_diagnostic_issues_fingerprint_chk CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_diagnostic_issues_status_chk CHECK (status IN ('new','recurring','regressed','fixed')),
    CONSTRAINT company_diagnostic_issues_count_chk CHECK (occurrence_count>0),
    CONSTRAINT company_diagnostic_issues_fixed_chk CHECK ((status='fixed')=(fixed_in_run_id IS NOT NULL))
);

CREATE INDEX company_diagnostic_issues_inbox_idx
    ON public.company_diagnostic_issues(company_id,status,updated_at DESC);
CREATE INDEX company_diagnostic_issues_filters_idx
    ON public.company_diagnostic_issues(company_id,producer,package,status);

CREATE OR REPLACE FUNCTION public.company_diagnostic_append_only_guard()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only', TG_TABLE_NAME USING ERRCODE='55000';
END;
$$;

CREATE TRIGGER company_diagnostic_runs_append_only
BEFORE UPDATE OR DELETE ON public.company_diagnostic_runs
FOR EACH ROW EXECUTE FUNCTION public.company_diagnostic_append_only_guard();
CREATE TRIGGER company_diagnostic_findings_append_only
BEFORE UPDATE OR DELETE ON public.company_diagnostic_findings
FOR EACH ROW EXECUTE FUNCTION public.company_diagnostic_append_only_guard();
CREATE TRIGGER company_diagnostic_annotations_append_only
BEFORE UPDATE OR DELETE ON public.company_diagnostic_annotations
FOR EACH ROW EXECUTE FUNCTION public.company_diagnostic_append_only_guard();

ALTER TABLE public.company_diagnostic_runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_diagnostic_findings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_diagnostic_annotations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_diagnostic_issues ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_diagnostic_runs
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_diagnostic_findings
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_diagnostic_annotations
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_diagnostic_issues
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_diagnostic_runs,public.company_diagnostic_findings,public.company_diagnostic_annotations,public.company_diagnostic_issues FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_diagnostic_append_only_guard() FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT ON public.company_diagnostic_runs,public.company_diagnostic_findings,public.company_diagnostic_annotations TO hsm_company_runtime;
        GRANT SELECT,INSERT,UPDATE ON public.company_diagnostic_issues TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_diagnostic_runs,public.company_diagnostic_findings,public.company_diagnostic_annotations,public.company_diagnostic_issues TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_diagnostic_runs IS
    'Append-only complete analyzer snapshots, revision-bound and evidence-referenced.';
COMMENT ON TABLE public.company_diagnostic_findings IS
    'Append-only normalized analyzer findings with no agent-authored claims.';
COMMENT ON TABLE public.company_diagnostic_annotations IS
    'Append-only agent explanations and patch proposals, always explicitly marked inferred.';
COMMENT ON TABLE public.company_diagnostic_issues IS
    'Disposable lifecycle projection over immutable diagnostic snapshots.';
