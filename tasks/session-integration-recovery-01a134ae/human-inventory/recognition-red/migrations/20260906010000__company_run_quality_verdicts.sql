-- Independently evaluated run-quality verdicts.
--
-- A terminal settlement receipt proves that Company OS closed the right run
-- consistently. It does not prove that the answer was accurate or useful.
-- This append-only ledger is the only authority projected as outcome quality:
-- generic run-execution events cannot manufacture a green quality verdict.

CREATE TABLE public.company_run_quality_verdicts (
    id                   UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID        NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id               UUID        NOT NULL,
    eval_run_id          UUID        NOT NULL,
    verdict_state        TEXT        NOT NULL,
    evaluator            TEXT        NOT NULL,
    evaluated_at         TIMESTAMPTZ NOT NULL,
    expires_at           TIMESTAMPTZ NOT NULL,
    scorer_version       TEXT        NOT NULL,
    dataset_content_hash TEXT        NOT NULL,
    evidence_refs        JSONB       NOT NULL,
    governance           JSONB       NOT NULL,
    idempotency_key      TEXT        NOT NULL,
    recorded_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_run_quality_verdicts_run_company_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_run_quality_verdicts_eval_company_fk
        FOREIGN KEY (company_id, eval_run_id)
        REFERENCES public.company_eval_runs(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_run_quality_verdicts_state_check
        CHECK (verdict_state IN ('pass', 'fail', 'needs_review')),
    CONSTRAINT company_run_quality_verdicts_evaluator_check
        CHECK (length(btrim(evaluator)) BETWEEN 1 AND 256),
    CONSTRAINT company_run_quality_verdicts_scorer_check
        CHECK (length(btrim(scorer_version)) BETWEEN 1 AND 256),
    CONSTRAINT company_run_quality_verdicts_dataset_check
        CHECK (dataset_content_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_run_quality_verdicts_expiry_check
        CHECK (expires_at > evaluated_at
               AND expires_at <= evaluated_at + interval '168 hours'),
    CONSTRAINT company_run_quality_verdicts_evidence_check
        CHECK (jsonb_typeof(evidence_refs) = 'array'
               AND jsonb_array_length(evidence_refs) BETWEEN 1 AND 50),
    CONSTRAINT company_run_quality_verdicts_governance_check
        CHECK (jsonb_typeof(governance) = 'object'),
    CONSTRAINT company_run_quality_verdicts_idempotency_check
        CHECK (idempotency_key ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,255}$'),
    CONSTRAINT company_run_quality_verdicts_idempotency_uq
        UNIQUE (company_id, run_id, idempotency_key)
);

CREATE INDEX company_run_quality_verdicts_latest_idx
    ON public.company_run_quality_verdicts(company_id, run_id, recorded_at DESC, id DESC);

CREATE OR REPLACE FUNCTION public.company_run_quality_verdict_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    eval_row public.company_eval_runs%ROWTYPE;
    evidence JSONB;
    run_finished_at TIMESTAMPTZ;
BEGIN
    SELECT finished_at INTO run_finished_at
      FROM public.agent_runs_stored
     WHERE company_id = NEW.company_id AND id = NEW.run_id
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'quality verdict run is not in the target company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF run_finished_at IS NULL THEN
        RAISE EXCEPTION 'quality verdict requires a canonically finished run'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT * INTO eval_row
      FROM public.company_eval_runs
     WHERE company_id = NEW.company_id AND id = NEW.eval_run_id
     FOR SHARE;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'quality verdict eval run is not in the target company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF eval_row.n_tasks <= 0 OR eval_row.scorer_version IS NULL
       OR btrim(eval_row.scorer_version) = ''
       OR eval_row.dataset_content_hash IS NULL THEN
        RAISE EXCEPTION 'quality verdict requires a complete eval instrument'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.scorer_version IS DISTINCT FROM eval_row.scorer_version
       OR NEW.dataset_content_hash IS DISTINCT FROM eval_row.dataset_content_hash THEN
        RAISE EXCEPTION 'quality verdict instrument does not match the eval run'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.dataset_content_hash IS DISTINCT FROM
       public.company_eval_dataset_content_hash(NEW.company_id) THEN
        RAISE EXCEPTION 'quality verdict eval dataset is no longer current'
            USING ERRCODE = 'check_violation';
    END IF;
    IF eval_row.summary #>> '{subject,kind}' IS DISTINCT FROM 'agent_run'
       OR eval_row.summary #>> '{subject,run_id}' IS DISTINCT FROM NEW.run_id::text THEN
        RAISE EXCEPTION 'quality verdict eval is not bound to the target agent run'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.evaluated_at IS DISTINCT FROM eval_row.finished_at THEN
        RAISE EXCEPTION 'quality verdict evaluated_at must equal the eval completion time'
            USING ERRCODE = 'check_violation';
    END IF;
    IF eval_row.finished_at < clock_timestamp() - interval '168 hours' THEN
        RAISE EXCEPTION 'quality verdict eval evidence is stale'
            USING ERRCODE = 'check_violation';
    END IF;
    IF (NEW.verdict_state = 'pass' AND NOT eval_row.passed)
       OR (NEW.verdict_state = 'fail' AND eval_row.passed) THEN
        RAISE EXCEPTION 'quality verdict state contradicts the eval result'
            USING ERRCODE = 'check_violation';
    END IF;

    FOR evidence IN SELECT value FROM jsonb_array_elements(NEW.evidence_refs)
    LOOP
        IF jsonb_typeof(evidence) <> 'object'
           OR jsonb_typeof(evidence->'kind') IS DISTINCT FROM 'string'
           OR jsonb_typeof(evidence->'id') IS DISTINCT FROM 'string'
           OR length(evidence->>'kind') NOT BETWEEN 1 AND 128
           OR length(evidence->>'id') NOT BETWEEN 1 AND 1024
           OR evidence->>'kind' IS DISTINCT FROM btrim(evidence->>'kind')
           OR evidence->>'id' IS DISTINCT FROM btrim(evidence->>'id') THEN
            RAISE EXCEPTION 'quality verdict evidence references require canonical bounded string kind and id'
                USING ERRCODE = 'check_violation';
        END IF;
        IF EXISTS (
            SELECT 1
              FROM jsonb_object_keys(evidence) AS field(name)
             WHERE field.name NOT IN ('kind', 'id', 'digest')
        ) THEN
            RAISE EXCEPTION 'quality verdict evidence references contain unknown fields'
                USING ERRCODE = 'check_violation';
        END IF;
        IF evidence ? 'digest'
           AND (jsonb_typeof(evidence->'digest') IS DISTINCT FROM 'string'
                OR evidence->>'digest' !~ '^sha256:[0-9a-f]{64}$') THEN
            RAISE EXCEPTION 'quality verdict evidence digest must be canonical sha256:<64 lowercase hex>'
                USING ERRCODE = 'check_violation';
        END IF;
    END LOOP;
    IF NOT EXISTS (
        SELECT 1 FROM jsonb_array_elements(NEW.evidence_refs) AS item(value)
         WHERE item.value->>'kind' = 'company_eval_run'
           AND item.value->>'id' = NEW.eval_run_id::text
    ) THEN
        RAISE EXCEPTION 'quality verdict evidence must reference its eval run'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_run_quality_verdict_validate_trg
BEFORE INSERT ON public.company_run_quality_verdicts
FOR EACH ROW EXECUTE FUNCTION public.company_run_quality_verdict_validate();

CREATE OR REPLACE FUNCTION public.company_run_quality_verdict_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_run_quality_verdicts is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_run_quality_verdict_immutable_trg
BEFORE UPDATE OR DELETE ON public.company_run_quality_verdicts
FOR EACH ROW EXECUTE FUNCTION public.company_run_quality_verdict_immutable_guard();

REVOKE ALL ON public.company_run_quality_verdicts FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_run_quality_verdicts TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        -- The run-story snapshot now reads both the dedicated quality ledger
        -- and terminal task events through the read-only pool. `task_events`
        -- predates the read-only allowlist and was not included there.
        GRANT SELECT ON public.company_run_quality_verdicts, public.company_eval_runs,
            public.company_eval_packs, public.task_events
            TO hsm_company_readonly;
        REVOKE INSERT, UPDATE, DELETE ON public.company_run_quality_verdicts,
            public.company_eval_runs, public.company_eval_packs, public.task_events
            FROM hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_run_quality_verdicts TO hsm_admin;
    END IF;
END
$do$;

COMMENT ON TABLE public.company_run_quality_verdicts IS
    'Append-only, eval-bound outcome-quality authority. Deliberately separate from terminal settlement integrity.';
