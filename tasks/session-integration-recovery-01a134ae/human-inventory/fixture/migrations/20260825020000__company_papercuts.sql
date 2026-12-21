-- Company-scoped operational friction. The inbox row is a mutable projection;
-- every observation is retained in the append-only occurrence ledger.

CREATE TABLE public.company_papercuts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    summary TEXT NOT NULL,
    latest_context TEXT,
    category TEXT NOT NULL,
    severity TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    occurrence_count INTEGER NOT NULL DEFAULT 1,
    latest_run_id UUID,
    latest_task_id UUID,
    latest_step_index INTEGER,
    latest_step_external_id TEXT,
    latest_tool_call_id TEXT,
    latest_tool_name TEXT,
    opened_by TEXT NOT NULL,
    last_observed_by TEXT NOT NULL,
    promoted_task_id UUID,
    promoted_at TIMESTAMPTZ,
    promoted_by TEXT,
    resolved_at TIMESTAMPTZ,
    resolved_by TEXT,
    resolution_note TEXT,
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_papercuts_company_id_id_uq UNIQUE(company_id,id),
    CONSTRAINT company_papercuts_fingerprint_chk CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_papercuts_summary_chk CHECK (
        btrim(summary)<>'' AND char_length(summary)<=500
    ),
    CONSTRAINT company_papercuts_context_chk CHECK (
        latest_context IS NULL OR char_length(latest_context)<=2000
    ),
    CONSTRAINT company_papercuts_category_chk CHECK (
        category IN ('dead-end','broken-tool','flaky-command','friction','other')
    ),
    CONSTRAINT company_papercuts_severity_chk CHECK (
        severity IN ('info','low','medium','high','critical')
    ),
    CONSTRAINT company_papercuts_status_chk CHECK (
        status IN ('open','promoted','resolved')
    ),
    CONSTRAINT company_papercuts_occurrence_count_chk CHECK (occurrence_count>0),
    CONSTRAINT company_papercuts_actor_chk CHECK (
        btrim(opened_by)<>'' AND char_length(opened_by)<=200
        AND btrim(last_observed_by)<>'' AND char_length(last_observed_by)<=200
    ),
    CONSTRAINT company_papercuts_step_requires_run_chk CHECK (
        (latest_step_index IS NULL AND latest_step_external_id IS NULL)
        OR latest_run_id IS NOT NULL
    ),
    CONSTRAINT company_papercuts_lifecycle_chk CHECK (
        (status='open' AND promoted_task_id IS NULL AND promoted_at IS NULL
            AND promoted_by IS NULL AND resolved_at IS NULL AND resolved_by IS NULL)
        OR (status='promoted' AND promoted_task_id IS NOT NULL AND promoted_at IS NOT NULL
            AND promoted_by IS NOT NULL AND resolved_at IS NULL AND resolved_by IS NULL)
        OR (status='resolved' AND promoted_task_id IS NULL AND promoted_at IS NULL
            AND promoted_by IS NULL AND resolved_at IS NOT NULL AND resolved_by IS NOT NULL)
    ),
    CONSTRAINT company_papercuts_run_fk FOREIGN KEY(company_id,latest_run_id)
        REFERENCES public.agent_runs_stored(company_id,id) ON DELETE SET NULL (latest_run_id),
    CONSTRAINT company_papercuts_task_fk FOREIGN KEY(company_id,latest_task_id)
        REFERENCES public.tasks(company_id,id) ON DELETE SET NULL (latest_task_id),
    CONSTRAINT company_papercuts_promoted_task_fk FOREIGN KEY(company_id,promoted_task_id)
        REFERENCES public.tasks(company_id,id)
);

CREATE UNIQUE INDEX company_papercuts_open_fingerprint_uq
    ON public.company_papercuts(company_id,fingerprint)
    WHERE status='open';
CREATE INDEX company_papercuts_inbox_idx
    ON public.company_papercuts(company_id,status,last_seen_at DESC);
CREATE INDEX company_papercuts_recurring_idx
    ON public.company_papercuts(company_id,occurrence_count DESC,last_seen_at DESC);

CREATE TABLE public.company_papercut_occurrences (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    papercut_id UUID NOT NULL,
    run_id UUID,
    task_id UUID,
    step_index INTEGER,
    step_external_id TEXT,
    tool_call_id TEXT,
    tool_name TEXT,
    authenticated_actor TEXT NOT NULL,
    evidence JSONB NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_papercut_occurrences_papercut_fk
        FOREIGN KEY(company_id,papercut_id)
        REFERENCES public.company_papercuts(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_papercut_occurrences_run_fk FOREIGN KEY(company_id,run_id)
        REFERENCES public.agent_runs_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_papercut_occurrences_task_fk FOREIGN KEY(company_id,task_id)
        REFERENCES public.tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_papercut_occurrences_step_requires_run_chk CHECK (
        (step_index IS NULL AND step_external_id IS NULL) OR run_id IS NOT NULL
    ),
    CONSTRAINT company_papercut_occurrences_actor_chk CHECK (
        btrim(authenticated_actor)<>'' AND char_length(authenticated_actor)<=200
    ),
    CONSTRAINT company_papercut_occurrences_evidence_chk CHECK (
        jsonb_typeof(evidence)='object'
        AND evidence->>'schema'='company_os.papercut_occurrence.v1'
    )
);

CREATE INDEX company_papercut_occurrences_timeline_idx
    ON public.company_papercut_occurrences(company_id,papercut_id,occurred_at DESC);

CREATE OR REPLACE FUNCTION public.company_papercut_occurrences_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
BEGIN
    IF TG_OP='DELETE'
       AND NOT EXISTS(SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_papercut_occurrences is append-only' USING ERRCODE='55000';
END;
$$;

CREATE TRIGGER company_papercut_occurrences_append_only
BEFORE UPDATE OR DELETE ON public.company_papercut_occurrences
FOR EACH ROW EXECUTE FUNCTION public.company_papercut_occurrences_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_record_papercut(
    p_company_id UUID,
    p_fingerprint TEXT,
    p_summary TEXT,
    p_context TEXT,
    p_category TEXT,
    p_severity TEXT,
    p_run_id UUID,
    p_task_id UUID,
    p_step_index INTEGER,
    p_step_external_id TEXT,
    p_tool_call_id TEXT,
    p_tool_name TEXT,
    p_actor TEXT
) RETURNS UUID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    papercut_id UUID;
    normalized_summary TEXT := btrim(regexp_replace(COALESCE(p_summary,''),'\s+',' ','g'));
    normalized_context TEXT := NULLIF(btrim(regexp_replace(COALESCE(p_context,''),'\s+',' ','g')),'');
    normalized_category TEXT := lower(btrim(COALESCE(p_category,'')));
    normalized_severity TEXT := lower(btrim(COALESCE(p_severity,'')));
    normalized_actor TEXT := btrim(COALESCE(p_actor,''));
    normalized_tool_name TEXT := NULLIF(btrim(COALESCE(p_tool_name,'')),'');
    observed_at TIMESTAMPTZ := clock_timestamp();
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'papercut tenant context mismatch' USING ERRCODE='42501';
    END IF;
    IF p_fingerprint !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'papercut fingerprint must be lowercase sha256' USING ERRCODE='23514';
    END IF;
    IF normalized_summary='' OR char_length(normalized_summary)>500 THEN
        RAISE EXCEPTION 'papercut summary must contain 1-500 characters' USING ERRCODE='23514';
    END IF;
    IF normalized_context IS NOT NULL AND char_length(normalized_context)>2000 THEN
        RAISE EXCEPTION 'papercut context must contain at most 2000 characters' USING ERRCODE='23514';
    END IF;
    IF normalized_category NOT IN ('dead-end','broken-tool','flaky-command','friction','other') THEN
        RAISE EXCEPTION 'invalid papercut category' USING ERRCODE='23514';
    END IF;
    IF normalized_severity NOT IN ('info','low','medium','high','critical') THEN
        RAISE EXCEPTION 'invalid papercut severity' USING ERRCODE='23514';
    END IF;
    IF normalized_actor='' OR char_length(normalized_actor)>200 THEN
        RAISE EXCEPTION 'authenticated papercut actor is required' USING ERRCODE='23514';
    END IF;
    IF (p_step_index IS NOT NULL OR NULLIF(btrim(COALESCE(p_step_external_id,'')),'') IS NOT NULL)
       AND p_run_id IS NULL THEN
        RAISE EXCEPTION 'papercut step link requires run_id' USING ERRCODE='23514';
    END IF;
    IF p_run_id IS NOT NULL AND NOT EXISTS(
        SELECT 1 FROM public.agent_runs_stored WHERE company_id=p_company_id AND id=p_run_id
    ) THEN
        RAISE EXCEPTION 'papercut run link is outside the company' USING ERRCODE='23503';
    END IF;
    IF p_task_id IS NOT NULL AND NOT EXISTS(
        SELECT 1 FROM public.tasks WHERE company_id=p_company_id AND id=p_task_id
    ) THEN
        RAISE EXCEPTION 'papercut task link is outside the company' USING ERRCODE='23503';
    END IF;
    IF p_run_id IS NOT NULL AND p_task_id IS NOT NULL AND EXISTS(
        SELECT 1 FROM public.agent_runs_stored
         WHERE company_id=p_company_id AND id=p_run_id
           AND task_id IS NOT NULL AND task_id<>p_task_id
    ) THEN
        RAISE EXCEPTION 'papercut run and task links disagree' USING ERRCODE='23514';
    END IF;

    INSERT INTO public.company_papercuts(
        company_id,fingerprint,summary,latest_context,category,severity,status,
        occurrence_count,latest_run_id,latest_task_id,latest_step_index,
        latest_step_external_id,latest_tool_call_id,latest_tool_name,
        opened_by,last_observed_by,first_seen_at,last_seen_at,created_at,updated_at
    ) VALUES(
        p_company_id,p_fingerprint,normalized_summary,normalized_context,
        normalized_category,normalized_severity,'open',1,p_run_id,p_task_id,p_step_index,
        NULLIF(btrim(COALESCE(p_step_external_id,'')),''),
        NULLIF(btrim(COALESCE(p_tool_call_id,'')),''),normalized_tool_name,
        normalized_actor,normalized_actor,observed_at,observed_at,observed_at,observed_at
    )
    ON CONFLICT(company_id,fingerprint) WHERE status='open'
    DO UPDATE SET
        occurrence_count=company_papercuts.occurrence_count+1,
        latest_context=EXCLUDED.latest_context,
        severity=CASE
            WHEN array_position(ARRAY['info','low','medium','high','critical'],EXCLUDED.severity)
               > array_position(ARRAY['info','low','medium','high','critical'],company_papercuts.severity)
            THEN EXCLUDED.severity ELSE company_papercuts.severity END,
        latest_run_id=EXCLUDED.latest_run_id,
        latest_task_id=EXCLUDED.latest_task_id,
        latest_step_index=EXCLUDED.latest_step_index,
        latest_step_external_id=EXCLUDED.latest_step_external_id,
        latest_tool_call_id=EXCLUDED.latest_tool_call_id,
        latest_tool_name=EXCLUDED.latest_tool_name,
        last_observed_by=EXCLUDED.last_observed_by,
        last_seen_at=observed_at,
        updated_at=observed_at
    RETURNING id INTO papercut_id;

    INSERT INTO public.company_papercut_occurrences(
        company_id,papercut_id,run_id,task_id,step_index,step_external_id,
        tool_call_id,tool_name,authenticated_actor,evidence,occurred_at
    ) VALUES(
        p_company_id,papercut_id,p_run_id,p_task_id,p_step_index,
        NULLIF(btrim(COALESCE(p_step_external_id,'')),''),
        NULLIF(btrim(COALESCE(p_tool_call_id,'')),''),normalized_tool_name,
        normalized_actor,jsonb_build_object(
            'schema','company_os.papercut_occurrence.v1',
            'summary',normalized_summary,
            'context',normalized_context,
            'category',normalized_category,
            'severity',normalized_severity,
            'run_id',p_run_id,
            'task_id',p_task_id,
            'step_index',p_step_index,
            'step_external_id',NULLIF(btrim(COALESCE(p_step_external_id,'')),''),
            'tool_call_id',NULLIF(btrim(COALESCE(p_tool_call_id,'')),''),
            'tool_name',normalized_tool_name
        ),observed_at
    );

    RETURN papercut_id;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_resolve_papercut(
    p_company_id UUID,
    p_papercut_id UUID,
    p_note TEXT,
    p_actor TEXT
) RETURNS TEXT
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    changed BOOLEAN;
    current_status TEXT;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'papercut tenant context mismatch' USING ERRCODE='42501';
    END IF;
    IF btrim(COALESCE(p_actor,''))='' OR char_length(btrim(p_actor))>200 THEN
        RAISE EXCEPTION 'authenticated papercut actor is required' USING ERRCODE='23514';
    END IF;
    UPDATE public.company_papercuts
       SET status='resolved',resolved_at=clock_timestamp(),resolved_by=btrim(p_actor),
           resolution_note=NULLIF(btrim(COALESCE(p_note,'')),''),updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_papercut_id AND status='open';
    changed := FOUND;
    IF changed THEN RETURN 'changed'; END IF;
    SELECT status INTO current_status
      FROM public.company_papercuts
     WHERE company_id=p_company_id AND id=p_papercut_id;
    IF NOT FOUND THEN RETURN 'missing'; END IF;
    IF current_status='resolved' THEN RETURN 'already_resolved'; END IF;
    RETURN 'conflict';
END;
$$;

CREATE OR REPLACE FUNCTION public.company_bind_papercut_promoted_task(
    p_company_id UUID,
    p_papercut_id UUID,
    p_task_id UUID,
    p_actor TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    changed BOOLEAN;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'papercut tenant context mismatch' USING ERRCODE='42501';
    END IF;
    IF btrim(COALESCE(p_actor,''))='' OR char_length(btrim(p_actor))>200 THEN
        RAISE EXCEPTION 'authenticated papercut actor is required' USING ERRCODE='23514';
    END IF;
    IF NOT EXISTS(SELECT 1 FROM public.tasks WHERE company_id=p_company_id AND id=p_task_id) THEN
        RAISE EXCEPTION 'promoted papercut task is outside the company' USING ERRCODE='23503';
    END IF;
    UPDATE public.company_papercuts
       SET status='promoted',promoted_task_id=p_task_id,promoted_at=clock_timestamp(),
           promoted_by=btrim(p_actor),updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_papercut_id AND status='open';
    changed := FOUND;
    IF changed THEN RETURN TRUE; END IF;
    RETURN EXISTS(
        SELECT 1 FROM public.company_papercuts
         WHERE company_id=p_company_id AND id=p_papercut_id
           AND status='promoted' AND promoted_task_id=p_task_id
    );
END;
$$;

ALTER TABLE public.company_papercuts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_papercut_occurrences ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_papercuts
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_papercut_occurrences
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_papercuts,public.company_papercut_occurrences FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_papercut(UUID,TEXT,TEXT,TEXT,TEXT,TEXT,UUID,UUID,INTEGER,TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_resolve_papercut(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_bind_papercut_promoted_task(UUID,UUID,UUID,TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_papercuts,public.company_papercut_occurrences TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_record_papercut(UUID,TEXT,TEXT,TEXT,TEXT,TEXT,UUID,UUID,INTEGER,TEXT,TEXT,TEXT,TEXT) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_resolve_papercut(UUID,UUID,TEXT,TEXT) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_bind_papercut_promoted_task(UUID,UUID,UUID,TEXT) TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_papercuts,public.company_papercut_occurrences TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_papercuts IS
    'Mutable inbox projection of company operational friction; immutable evidence lives in company_papercut_occurrences.';
COMMENT ON TABLE public.company_papercut_occurrences IS
    'Append-only authenticated observations behind Company OS papercut aggregation.';
