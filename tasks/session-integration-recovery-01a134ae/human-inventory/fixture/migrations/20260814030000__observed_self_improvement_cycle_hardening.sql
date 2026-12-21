-- One immutable artifact for the first fully observed self-improvement cycle.
--
-- The existing trace, self-improvement, quality-ratchet, promotion, and
-- context tables remain the source ledgers.  This table is the close-out
-- ledger: it is populated only by the database finalizer below, which joins
-- those ledgers and recomputes every acceptance condition.

-- Canonical composite identities used by the cycle ledger and its evidence.
CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_runs_stored_company_id_id
    ON public.agent_runs_stored(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_run_traces_company_id_id
    ON public.agent_run_traces(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_run_failure_events_company_id_id
    ON public.run_failure_events(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_self_improvement_proposals_company_id_id
    ON public.self_improvement_proposals(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_si_eval_runs_company_id_id
    ON public.si_eval_runs(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_quality_ratchet_company_id_id
    ON public.company_quality_ratchet(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_trace_skill_promotions_company_id_id
    ON public.trace_skill_promotions(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_skills_company_id_id
    ON public.company_skills(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_self_improvement_applies_company_id_id
    ON public.self_improvement_applies(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_governance_events_stored_company_id_id
    ON public.governance_events_stored(company_id, id);

-- Persist the canonical skill identity that was actually exposed to a worker.
ALTER TABLE public.agent_run_traces
    ADD COLUMN IF NOT EXISTS skill_snapshot_skill_id UUID,
    ADD COLUMN IF NOT EXISTS skill_snapshot_version TEXT,
    ADD COLUMN IF NOT EXISTS skill_snapshot_content_sha256 TEXT;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid='public.agent_run_traces'::regclass
           AND conname='agent_run_traces_skill_snapshot_skill_fk'
    ) THEN
        ALTER TABLE public.agent_run_traces
            ADD CONSTRAINT agent_run_traces_skill_snapshot_skill_fk
                FOREIGN KEY (company_id, skill_snapshot_skill_id)
                REFERENCES public.company_skills(company_id, id)
                ON DELETE SET NULL (skill_snapshot_skill_id) NOT VALID;
    END IF;
END $$;

-- Reconcile the trace-derived lane with the self-improvement lane.  A
-- self-improvement proposal may still be created by older callers without a
-- trace, but a cycle cannot close without this exact trace binding.
ALTER TABLE public.self_improvement_proposals
    ADD COLUMN IF NOT EXISTS trace_id UUID;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid='public.self_improvement_proposals'::regclass
           AND conname='self_improvement_proposals_trace_tenant_fk'
    ) THEN
        ALTER TABLE public.self_improvement_proposals
            ADD CONSTRAINT self_improvement_proposals_trace_tenant_fk
                FOREIGN KEY (company_id, trace_id)
                REFERENCES public.agent_run_traces(company_id, id)
                ON DELETE SET NULL (trace_id) NOT VALID;
    END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS uq_self_improvement_proposals_company_trace
    ON public.self_improvement_proposals(company_id, trace_id)
    WHERE trace_id IS NOT NULL;

ALTER TABLE public.trace_skill_promotions
    ADD COLUMN IF NOT EXISTS self_improvement_proposal_id UUID;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid='public.trace_skill_promotions'::regclass
           AND conname='trace_skill_promotions_si_proposal_tenant_fk'
    ) THEN
        ALTER TABLE public.trace_skill_promotions
            ADD CONSTRAINT trace_skill_promotions_si_proposal_tenant_fk
                FOREIGN KEY (company_id, self_improvement_proposal_id)
                REFERENCES public.self_improvement_proposals(company_id, id)
                ON DELETE SET NULL (self_improvement_proposal_id) NOT VALID;
    END IF;
END $$;

-- Effectiveness is not mature merely because a score was written.  The
-- measurement path stamps both maturity and the rollback eligibility it left
-- behind; the finalizer requires both values.
ALTER TABLE public.self_improvement_applies
    ADD COLUMN IF NOT EXISTS effectiveness_matured_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS rollback_eligible BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS rollback_eligibility JSONB NOT NULL DEFAULT '{}'::jsonb;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM pg_constraint
         WHERE conrelid = 'public.self_improvement_applies'::regclass
           AND conname = 'self_improvement_applies_rollback_eligibility_object_chk'
    ) THEN
        ALTER TABLE public.self_improvement_applies
            ADD CONSTRAINT self_improvement_applies_rollback_eligibility_object_chk
                CHECK (jsonb_typeof(rollback_eligibility) = 'object');
    END IF;
END;
$$;

-- The cycle's foreign keys all carry company_id.  A UUID copied from another
-- tenant therefore cannot be smuggled into an otherwise valid-looking row.
CREATE TABLE IF NOT EXISTS public.company_observed_si_cycles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,

    source_run_id UUID NOT NULL,
    source_trace_id UUID NOT NULL,
    failure_event_id UUID NOT NULL,
    proposal_id UUID NOT NULL,
    eval_run_id UUID NOT NULL,
    ratchet_id UUID NOT NULL,
    promotion_id UUID NOT NULL,
    promoted_skill_id UUID NOT NULL,

    exposure_run_id UUID NOT NULL,
    exposure_trace_id UUID NOT NULL,
    exposure_receipt_id UUID NOT NULL,
    outcome_apply_id UUID NOT NULL,

    proposal_receipt_id UUID NOT NULL,
    eval_receipt_id UUID NOT NULL,
    ratchet_receipt_id UUID NOT NULL,
    promotion_receipt_id UUID NOT NULL,
    outcome_receipt_id UUID NOT NULL,
    finalization_receipt_id UUID NOT NULL,

    evidence JSONB NOT NULL,
    evidence_digest TEXT NOT NULL CHECK (evidence_digest ~ '^[0-9a-f]{64}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_observed_si_cycles_run_fk
        FOREIGN KEY (company_id, source_run_id)
        REFERENCES public.agent_runs_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_trace_fk
        FOREIGN KEY (company_id, source_trace_id)
        REFERENCES public.agent_run_traces(company_id, id),
    CONSTRAINT company_observed_si_cycles_failure_fk
        FOREIGN KEY (company_id, failure_event_id)
        REFERENCES public.run_failure_events(company_id, id),
    CONSTRAINT company_observed_si_cycles_proposal_fk
        FOREIGN KEY (company_id, proposal_id)
        REFERENCES public.self_improvement_proposals(company_id, id),
    CONSTRAINT company_observed_si_cycles_eval_fk
        FOREIGN KEY (company_id, eval_run_id)
        REFERENCES public.si_eval_runs(company_id, id),
    CONSTRAINT company_observed_si_cycles_ratchet_fk
        FOREIGN KEY (company_id, ratchet_id)
        REFERENCES public.company_quality_ratchet(company_id, id),
    CONSTRAINT company_observed_si_cycles_promotion_fk
        FOREIGN KEY (company_id, promotion_id)
        REFERENCES public.trace_skill_promotions(company_id, id),
    CONSTRAINT company_observed_si_cycles_skill_fk
        FOREIGN KEY (company_id, promoted_skill_id)
        REFERENCES public.company_skills(company_id, id),
    CONSTRAINT company_observed_si_cycles_exposure_run_fk
        FOREIGN KEY (company_id, exposure_run_id)
        REFERENCES public.agent_runs_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_exposure_trace_fk
        FOREIGN KEY (company_id, exposure_trace_id)
        REFERENCES public.agent_run_traces(company_id, id),
    CONSTRAINT company_observed_si_cycles_exposure_receipt_fk
        FOREIGN KEY (company_id, exposure_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_apply_fk
        FOREIGN KEY (company_id, outcome_apply_id)
        REFERENCES public.self_improvement_applies(company_id, id),
    CONSTRAINT company_observed_si_cycles_proposal_receipt_fk
        FOREIGN KEY (company_id, proposal_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_eval_receipt_fk
        FOREIGN KEY (company_id, eval_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_ratchet_receipt_fk
        FOREIGN KEY (company_id, ratchet_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_promotion_receipt_fk
        FOREIGN KEY (company_id, promotion_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_outcome_receipt_fk
        FOREIGN KEY (company_id, outcome_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_final_receipt_fk
        FOREIGN KEY (company_id, finalization_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id),
    CONSTRAINT company_observed_si_cycles_distinct_runs_chk
        CHECK (source_run_id <> exposure_run_id),
    CONSTRAINT company_observed_si_cycles_distinct_traces_chk
        CHECK (source_trace_id <> exposure_trace_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS company_observed_si_cycles_identity_uq
    ON public.company_observed_si_cycles
       (company_id, source_run_id, source_trace_id, proposal_id, promotion_id);
CREATE INDEX IF NOT EXISTS company_observed_si_cycles_company_created_idx
    ON public.company_observed_si_cycles(company_id, created_at DESC);

CREATE OR REPLACE FUNCTION public.company_observed_si_cycles_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion is the one deliberate erasure boundary for all tenant
    -- data.  Outside that cascade, a cycle is immutable evidence.
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION USING ERRCODE = '55000',
        MESSAGE = 'company_observed_si_cycles is append-only';
END;
$$;

DROP TRIGGER IF EXISTS company_observed_si_cycles_append_only
    ON public.company_observed_si_cycles;
CREATE TRIGGER company_observed_si_cycles_append_only
BEFORE UPDATE OR DELETE ON public.company_observed_si_cycles
FOR EACH ROW EXECUTE FUNCTION public.company_observed_si_cycles_forbid_mutation();

-- Database-owned close-out.  The caller supplies identifiers only; all
-- verdicts, tenant joins, receipt identities, content hashes, and evidence
-- are recomputed here.  Missing evidence raises rather than producing a
-- partial or advisory cycle row.
CREATE OR REPLACE FUNCTION public.company_finalize_observed_si_cycle(
    p_company_id UUID,
    p_source_run_id UUID,
    p_source_trace_id UUID,
    p_failure_event_id UUID,
    p_proposal_id UUID,
    p_eval_run_id UUID,
    p_ratchet_id UUID,
    p_promotion_id UUID,
    p_exposure_run_id UUID,
    p_exposure_trace_id UUID,
    p_outcome_apply_id UUID
) RETURNS UUID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    source_run RECORD;
    source_trace RECORD;
    failure RECORD;
    proposal RECORD;
    eval RECORD;
    pack_company UUID;
    pack_frozen_at TIMESTAMPTZ;
    target_count BIGINT;
    source_is_target BOOLEAN;
    target_without_steps BIGINT;
    ratchet RECORD;
    current_bound NUMERIC;
    apply_row RECORD;
    promotion RECORD;
    skill RECORD;
    exposure_run RECORD;
    exposure_trace RECORD;
    exposure_receipt UUID;
    proposal_receipt UUID;
    eval_receipt UUID;
    ratchet_receipt UUID;
    promotion_receipt UUID;
    outcome_receipt UUID;
    cycle_id UUID := gen_random_uuid();
    final_receipt UUID := gen_random_uuid();
    evidence JSONB;
    evidence_digest TEXT;
    existing_cycle RECORD;
    post_rate DOUBLE PRECISION;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE = '42501', MESSAGE = 'observed cycle tenant context mismatch';
    END IF;

    -- Serialize retries and concurrent finalizers for the same logical cycle.
    -- The unique index is the last line of defense; the advisory lock makes a
    -- retry return the already-published immutable artifact instead of racing
    -- its final receipt insert.
    PERFORM pg_advisory_xact_lock(
        20260813,
        hashtext(format('%s:%s:%s:%s:%s', p_company_id, p_source_run_id,
                        p_source_trace_id, p_proposal_id, p_promotion_id))
    );
    SELECT c.*
      INTO existing_cycle
      FROM public.company_observed_si_cycles c
     WHERE c.company_id = p_company_id
       AND c.source_run_id = p_source_run_id
       AND c.source_trace_id = p_source_trace_id
       AND c.proposal_id = p_proposal_id
       AND c.promotion_id = p_promotion_id;
    IF existing_cycle.id IS NOT NULL THEN
        IF existing_cycle.failure_event_id IS DISTINCT FROM p_failure_event_id
           OR existing_cycle.eval_run_id IS DISTINCT FROM p_eval_run_id
           OR existing_cycle.ratchet_id IS DISTINCT FROM p_ratchet_id
           OR existing_cycle.exposure_run_id IS DISTINCT FROM p_exposure_run_id
           OR existing_cycle.exposure_trace_id IS DISTINCT FROM p_exposure_trace_id
           OR existing_cycle.outcome_apply_id IS DISTINCT FROM p_outcome_apply_id THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='observed cycle retry supplied artifact ids that conflict with immutable evidence';
        END IF;
        RETURN existing_cycle.id;
    END IF;

    SELECT r.id, r.task_id, r.status, r.finished_at
      INTO source_run
      FROM public.agent_runs_stored r
     WHERE r.company_id = p_company_id AND r.id = p_source_run_id
     FOR SHARE;
    IF source_run.id IS NULL OR source_run.finished_at IS NULL
       OR source_run.status NOT IN ('error','timeout','cancelled') THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle source run is not a terminal failure';
    END IF;

    SELECT t.id, t.run_id, t.task_id, t.actor, t.outcome, t.failure_class,
           t.created_at, (SELECT count(*) FROM public.agent_run_trace_steps s WHERE s.trace_id=t.id) AS step_count
      INTO source_trace
      FROM public.agent_run_traces t
     WHERE t.company_id = p_company_id AND t.id = p_source_trace_id
     FOR SHARE;
    IF source_trace.id IS NULL OR source_trace.run_id IS DISTINCT FROM p_source_run_id
       OR source_trace.outcome NOT IN ('error','timeout','cancelled')
       OR btrim(COALESCE(source_trace.failure_class,'')) = ''
       OR source_trace.step_count = 0 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle source trace is missing exact non-empty failure evidence';
    END IF;

    SELECT f.id, f.run_id, f.failure_class
      INTO failure
      FROM public.run_failure_events f
     WHERE f.company_id = p_company_id AND f.id = p_failure_event_id
     FOR SHARE;
    IF failure.id IS NULL OR failure.run_id IS DISTINCT FROM p_source_run_id
       OR failure.failure_class IS DISTINCT FROM source_trace.failure_class THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle failure is not bound to the source run and trace';
    END IF;

    SELECT p.id, p.company_id, p.failure_event_id, p.trace_id, p.status,
           p.replay_passed, p.target_surface, p.patch_kind
      INTO proposal
      FROM public.self_improvement_proposals p
     WHERE p.company_id = p_company_id AND p.id = p_proposal_id
     FOR SHARE;
    IF proposal.id IS NULL OR proposal.failure_event_id IS DISTINCT FROM p_failure_event_id
       OR proposal.trace_id IS DISTINCT FROM p_source_trace_id
       OR proposal.status <> 'applied' THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle proposal is not trace-linked and applied';
    END IF;

    SELECT e.id, e.pack_id, e.stage, e.passed, e.result
      INTO eval
      FROM public.si_eval_runs e
     WHERE e.company_id = p_company_id AND e.id = p_eval_run_id
       AND e.proposal_id = p_proposal_id
     FOR SHARE;
    IF eval.id IS NULL OR eval.stage <> 'trace_replay' OR eval.passed IS NOT TRUE
       OR (eval.result->>'passed')::BOOLEAN IS DISTINCT FROM TRUE
       OR eval.pack_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle requires a passed configured trace replay eval';
    END IF;

    SELECT p.company_id, p.frozen_at
      INTO pack_company, pack_frozen_at
      FROM public.si_benchmark_packs p
     WHERE p.id = eval.pack_id;
    IF pack_company IS DISTINCT FROM p_company_id OR pack_frozen_at IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle eval pack is not frozen and tenant-bound';
    END IF;
    SELECT count(*) INTO target_count
      FROM public.si_benchmark_traces bt
      JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
     WHERE bt.pack_id = eval.pack_id
       AND pack.company_id = p_company_id
       AND bt.role = 'target';
    SELECT EXISTS(
        SELECT 1 FROM public.si_benchmark_traces bt
        JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
         WHERE bt.pack_id = eval.pack_id AND bt.role = 'target'
           AND pack.company_id = p_company_id
           AND bt.trace_id = p_source_trace_id
    ) INTO source_is_target;
    SELECT count(*) INTO target_without_steps
      FROM public.si_benchmark_traces bt
      JOIN public.si_benchmark_packs pack ON pack.id = bt.pack_id
      LEFT JOIN public.agent_run_traces t ON t.id = bt.trace_id
     WHERE bt.pack_id = eval.pack_id AND bt.role = 'target'
       AND pack.company_id = p_company_id
       AND (t.company_id IS DISTINCT FROM p_company_id
            OR NOT EXISTS (SELECT 1 FROM public.agent_run_trace_steps s WHERE s.trace_id=bt.trace_id));
    IF target_count = 0 OR NOT source_is_target OR target_without_steps <> 0 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle eval lacks configured non-empty target traces';
    END IF;

    SELECT q.id, q.metric, q.metric_key, q.dataset_content_hash,
           q.bound_value, q.direction, q.higher_is_better
      INTO ratchet
      FROM public.company_quality_ratchet q
     WHERE q.company_id = p_company_id AND q.id = p_ratchet_id
     FOR SHARE;
    current_bound := public.company_quality_bound(
        p_company_id, 'failure_class_7d', source_trace.failure_class,
        repeat('0',64));
    IF ratchet.id IS NULL OR ratchet.metric <> 'failure_class_7d'
       OR ratchet.metric_key IS DISTINCT FROM source_trace.failure_class
       OR ratchet.dataset_content_hash <> repeat('0',64)
       OR ratchet.direction NOT IN ('establish','raise')
       OR current_bound IS NULL OR ratchet.bound_value IS DISTINCT FROM current_bound THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle quality ratchet is not the current absolute bound';
    END IF;

    SELECT a.id, a.proposal_id, a.outcome, a.effectiveness_score,
           a.effectiveness_checked_at, a.effectiveness_matured_at,
           a.rollback_eligible, a.evidence, a.created_at
      INTO apply_row
      FROM public.self_improvement_applies a
     WHERE a.company_id = p_company_id AND a.id = p_outcome_apply_id
       AND a.proposal_id = p_proposal_id
     FOR SHARE;
    post_rate := NULLIF(apply_row.evidence #>> '{measurement,post_rate_7d}','')::DOUBLE PRECISION;
    IF apply_row.id IS NULL OR apply_row.outcome <> 'applied'
       OR apply_row.effectiveness_score IS NULL
       OR apply_row.effectiveness_checked_at IS NULL
       OR apply_row.effectiveness_matured_at IS NULL
       OR apply_row.effectiveness_matured_at < apply_row.effectiveness_checked_at
       OR apply_row.rollback_eligible IS NOT TRUE
       OR post_rate IS NULL OR post_rate > current_bound THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle effectiveness is not mature, absolute, and rollback-eligible';
    END IF;

    SELECT tsp.id, tsp.trace_id, tsp.status, tsp.verifier, tsp.proposed_by,
           tsp.promoted_skill_id, tsp.verified_at, tsp.self_improvement_proposal_id
      INTO promotion
      FROM public.trace_skill_promotions tsp
     WHERE tsp.company_id = p_company_id AND tsp.id = p_promotion_id
     FOR SHARE;
    IF promotion.id IS NULL OR promotion.trace_id IS DISTINCT FROM p_source_trace_id
       OR promotion.status <> 'promoted'
       OR promotion.verifier IS NULL
       OR promotion.self_improvement_proposal_id IS DISTINCT FROM p_proposal_id
       OR promotion.promoted_skill_id IS NULL
       OR promotion.verified_at IS NULL
       OR lower(btrim(promotion.verifier)) = lower(btrim(source_trace.actor))
       OR lower(btrim(promotion.verifier)) = lower(btrim(promotion.proposed_by))
       OR NOT EXISTS (
           SELECT 1 FROM public.company_agents a
            WHERE a.company_id=p_company_id AND a.name=promotion.verifier
              AND a.status='active' AND lower(a.role) IN ('owner','admin')
       ) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle promotion lacks a separate authorized verifier';
    END IF;

    SELECT s.id, s.slug, s.contract_version, s.version, s.owner_ref,
           s.metadata, s.permissions, s.required_tools, s.expected_artifacts,
           s.eval_fixtures, s.governance_class, s.lifecycle,
           s.promotion_evidence, s.content_sha256, s.body
      INTO skill
      FROM public.company_skills s
     WHERE s.company_id = p_company_id AND s.id = promotion.promoted_skill_id
     FOR SHARE;
    IF skill.id IS NULL OR skill.contract_version <> 'hsm.company_skill.v1'
       OR btrim(COALESCE(skill.owner_ref,'')) = ''
       OR skill.lifecycle <> 'promoted'
       OR btrim(COALESCE(skill.version,'')) = '' OR skill.version = '0.0.0-imported'
       OR jsonb_typeof(skill.metadata) <> 'object'
       OR jsonb_typeof(skill.permissions) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.permissions) = 'array'
                                  THEN skill.permissions ELSE '[]'::jsonb END) = 0
       OR cardinality(skill.required_tools) = 0
       OR jsonb_typeof(skill.expected_artifacts) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.expected_artifacts) = 'array'
                                  THEN skill.expected_artifacts ELSE '[]'::jsonb END) = 0
       OR jsonb_typeof(skill.eval_fixtures) <> 'array'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.eval_fixtures) = 'array'
                                  THEN skill.eval_fixtures ELSE '[]'::jsonb END) = 0
       OR skill.content_sha256 !~ '^[0-9a-f]{64}$'
       OR jsonb_typeof(skill.promotion_evidence) <> 'object'
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.promotion_evidence->'trace_ids') = 'array'
                                  THEN skill.promotion_evidence->'trace_ids' ELSE '[]'::jsonb END) = 0
       OR jsonb_array_length(CASE WHEN jsonb_typeof(skill.promotion_evidence->'gate_verdicts') = 'array'
                                  THEN skill.promotion_evidence->'gate_verdicts' ELSE '[]'::jsonb END) = 0
       OR btrim(COALESCE(skill.body,'')) = '' THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle promoted skill lacks canonical versioned evidence';
    END IF;

    SELECT r.id, r.status, r.finished_at INTO exposure_run
      FROM public.agent_runs_stored r
     WHERE r.company_id=p_company_id AND r.id=p_exposure_run_id
     FOR SHARE;
    SELECT t.id, t.run_id, t.outcome, t.created_at, t.context_snapshot,
           t.skill_snapshot_skill_id, t.skill_snapshot_version,
           t.skill_snapshot_content_sha256,
           (SELECT count(*) FROM public.agent_run_trace_steps s WHERE s.trace_id=t.id) AS step_count
      INTO exposure_trace
      FROM public.agent_run_traces t
     WHERE t.company_id=p_company_id AND t.id=p_exposure_trace_id
     FOR SHARE;
    IF exposure_run.id IS NULL OR exposure_run.status <> 'success'
       OR exposure_run.finished_at IS NULL
       OR exposure_trace.id IS NULL
       OR exposure_trace.run_id IS DISTINCT FROM p_exposure_run_id
       OR exposure_trace.outcome <> 'success'
       OR exposure_trace.created_at <= promotion.verified_at
       OR exposure_trace.step_count = 0
       OR exposure_trace.skill_snapshot_skill_id IS DISTINCT FROM skill.id
       OR exposure_trace.skill_snapshot_version IS DISTINCT FROM skill.version
       OR exposure_trace.skill_snapshot_content_sha256 IS DISTINCT FROM skill.content_sha256
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'skill_id') IS DISTINCT FROM skill.id::TEXT
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'version') IS DISTINCT FROM skill.version
       OR (exposure_trace.context_snapshot->'canonical_skill'->>'content_sha256') IS DISTINCT FROM skill.content_sha256 THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle lacks exact next-run canonical skill exposure';
    END IF;

    SELECT e.id INTO exposure_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='canonical_skill_context_exposed'
       AND e.subject_type='agent_run' AND e.subject_id=p_exposure_run_id::TEXT
       AND (e.payload->>'trace_id')=p_exposure_trace_id::TEXT
       AND (e.payload->>'skill_id')=skill.id::TEXT
       AND (e.payload->>'version')=skill.version
       AND (e.payload->>'content_sha256')=skill.content_sha256
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    IF exposure_receipt IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle canonical skill exposure receipt is missing';
    END IF;

    SELECT e.id INTO proposal_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='trace_skill_proposed'
       AND e.subject_type='trace_skill_promotion' AND e.subject_id=p_promotion_id::TEXT
       AND e.payload->>'trace_id'=p_source_trace_id::TEXT
       AND e.payload->>'self_improvement_proposal_id'=p_proposal_id::TEXT
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO eval_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_proposal_replayed'
       AND e.subject_type='self_improvement_proposal' AND e.subject_id=p_proposal_id::TEXT
       AND e.payload#>>'{outcome,proposal_id}'=p_proposal_id::TEXT
       AND e.payload#>>'{outcome,eval_run_id}'=p_eval_run_id::TEXT
       AND e.payload#>>'{outcome,eval_pack_id}'=eval.pack_id::TEXT
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO ratchet_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_quality_ratchet_checked'
       AND e.subject_type='self_improvement_apply' AND e.subject_id=p_outcome_apply_id::TEXT
       AND e.payload->>'proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'ratchet_id'=p_ratchet_id::TEXT
       AND (e.payload->>'ratchet_bound')::NUMERIC=current_bound
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO outcome_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='self_improvement_effectiveness_checked'
       AND e.subject_type='self_improvement_apply' AND e.subject_id=p_outcome_apply_id::TEXT
       AND e.payload->>'proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'ratchet_id'=p_ratchet_id::TEXT
       AND (e.payload->>'ratchet_bound')::NUMERIC=current_bound
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    SELECT e.id INTO promotion_receipt
      FROM public.governance_events_stored e
     WHERE e.company_id=p_company_id AND e.origin='system'
       AND e.action='trace_skill_promoted'
       AND e.subject_type='trace_skill_promotion' AND e.subject_id=p_promotion_id::TEXT
       AND e.payload->>'trace_id'=p_source_trace_id::TEXT
       AND e.payload->>'self_improvement_proposal_id'=p_proposal_id::TEXT
       AND e.payload->>'skill_id'=skill.id::TEXT
       AND e.payload->>'version'=skill.version
       AND e.payload->>'content_sha256'=skill.content_sha256
     ORDER BY e.created_at DESC, e.id DESC LIMIT 1;
    IF proposal_receipt IS NULL OR eval_receipt IS NULL OR ratchet_receipt IS NULL
       OR outcome_receipt IS NULL OR promotion_receipt IS NULL
       OR ratchet_receipt = outcome_receipt THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'observed cycle system governance receipts are incomplete';
    END IF;

    evidence := jsonb_build_object(
        'schema','company_os.observed_self_improvement_cycle.v1',
        'source_run_id',p_source_run_id,
        'source_trace_id',p_source_trace_id,
        'failure_event_id',p_failure_event_id,
        'proposal_id',p_proposal_id,
        'eval_run_id',p_eval_run_id,
        'eval_pack_id',eval.pack_id,
        'ratchet_id',p_ratchet_id,
        'ratchet_bound',current_bound,
        'ratchet_passed',true,
        'promotion_id',p_promotion_id,
        'verifier',promotion.verifier,
        'promoted_skill_id',skill.id,
        'skill_slug',skill.slug,
        'skill_version',skill.version,
        'content_sha256',skill.content_sha256,
        'exposure_run_id',p_exposure_run_id,
        'exposure_trace_id',p_exposure_trace_id,
        'exposure_receipt_id',exposure_receipt,
        'outcome_apply_id',p_outcome_apply_id,
        'effectiveness_score',apply_row.effectiveness_score,
        'post_rate_7d',post_rate,
        'rollback_eligible',apply_row.rollback_eligible,
        'receipts',jsonb_build_object(
            'proposal',proposal_receipt,'eval',eval_receipt,
            'ratchet',ratchet_receipt,'promotion',promotion_receipt,
            'outcome',outcome_receipt)
    );
    evidence_digest := encode(sha256(convert_to(evidence::TEXT,'UTF8')),'hex');

    INSERT INTO public.governance_events_stored(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        final_receipt,p_company_id,'database:observed-si-finalizer',
        'observed_self_improvement_cycle_finalized','observed_si_cycle',cycle_id::TEXT,
        jsonb_build_object('schema','company_os.observed_self_improvement_cycle_finalized.v1',
                           'cycle_id',cycle_id,'evidence_digest',evidence_digest,
                           'evidence',evidence),'info','system'
    );

    INSERT INTO public.company_observed_si_cycles(
        id,company_id,source_run_id,source_trace_id,failure_event_id,proposal_id,
        eval_run_id,ratchet_id,promotion_id,promoted_skill_id,exposure_run_id,
        exposure_trace_id,exposure_receipt_id,outcome_apply_id,proposal_receipt_id,
        eval_receipt_id,ratchet_receipt_id,promotion_receipt_id,outcome_receipt_id,
        finalization_receipt_id,evidence,evidence_digest
    ) VALUES (
        cycle_id,p_company_id,p_source_run_id,p_source_trace_id,p_failure_event_id,
        p_proposal_id,p_eval_run_id,p_ratchet_id,p_promotion_id,skill.id,
        p_exposure_run_id,p_exposure_trace_id,exposure_receipt,p_outcome_apply_id,
        proposal_receipt,eval_receipt,ratchet_receipt,promotion_receipt,
        outcome_receipt,final_receipt,evidence,evidence_digest
    );
    RETURN cycle_id;
END;
$$;

COMMENT ON FUNCTION public.company_finalize_observed_si_cycle(UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID)
IS 'Fail-closed database finalizer for one observed trace -> eval -> ratchet -> promotion -> exposure -> mature outcome cycle.';

REVOKE ALL ON public.company_observed_si_cycles FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_finalize_observed_si_cycle(UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_observed_si_cycles TO hsm_company_runtime,hsm_company_reconciler,hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_finalize_observed_si_cycle(UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID)
            TO hsm_company_runtime,hsm_company_reconciler;
    END IF;
END $$;
