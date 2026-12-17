-- Dataset-scoped promotion gate (bead hsm-governance-dataset-scoped-comparisons-f12).
--
-- eval_company_promotion_gate already rejects cross-scorer-version comparisons
-- ("comparing across instruments is meaningless"). The dataset pin
-- (20260730000000) is the same class of instrument: a candidate run and a
-- baseline run measured on different pack content are not comparable either.
-- This replacement adds that precondition, mirroring the scorer_version rule
-- exactly (IS DISTINCT FROM — two legacy NULL pins compare as equal, same as
-- two NULL scorer_versions), and records both pins in gate_reasons for audit.

CREATE OR REPLACE FUNCTION eval_company_promotion_gate(
    p_company   UUID,
    p_candidate TEXT,
    p_baseline  TEXT
)
RETURNS UUID
LANGUAGE plpgsql
AS $$
DECLARE
    -- Governance constants (documented so the gun stays visibly holstered).
    c_min_reviews    CONSTANT INT     := 20;    -- n=1 is nowhere near this
    c_max_override   CONSTANT NUMERIC := 0.20;  -- matches dashboard "scorer suspect"
    c_min_gain       CONSTANT NUMERIC := 0.0;   -- candidate must not regress vs baseline

    v_cand            company_eval_runs%ROWTYPE;
    v_base            company_eval_runs%ROWTYPE;
    v_firing          INT;
    v_reviewed        INT;
    v_overrides       INT;
    v_override_rate   NUMERIC;
    v_decision        TEXT := 'hold';
    v_auto            BOOL := FALSE;
    v_reasons         JSONB := '{}'::jsonb;
    v_id              UUID;
    v_cross_version   BOOL := FALSE;
    v_cross_dataset   BOOL := FALSE;
    v_regressed       BOOL := FALSE;
BEGIN
    SELECT * INTO v_cand FROM company_eval_runs
        WHERE company_id = p_company AND candidate = p_candidate
        ORDER BY finished_at DESC LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'candidate run % not found for company %', p_candidate, p_company;
    END IF;

    IF p_baseline IS NOT NULL THEN
        SELECT * INTO v_base FROM company_eval_runs
            WHERE company_id = p_company AND candidate = p_baseline
            ORDER BY finished_at DESC LIMIT 1;
    END IF;

    -- Precondition 1: no cross-scorer-version comparison (invalid by construction).
    IF v_base.candidate IS NOT NULL
       AND v_cand.scorer_version IS DISTINCT FROM v_base.scorer_version THEN
        v_cross_version := TRUE;
    END IF;

    -- Precondition 1b: no cross-dataset comparison (the dataset is an
    -- instrument too — see 20260730000000__eval_run_dataset_content_hash.sql).
    IF v_base.candidate IS NOT NULL
       AND v_cand.dataset_content_hash IS DISTINCT FROM v_base.dataset_content_hash THEN
        v_cross_dataset := TRUE;
    END IF;

    -- Precondition 2: candidate must not regress vs baseline.
    IF v_base.candidate IS NOT NULL
       AND COALESCE(v_cand.mean_score, 0) < COALESCE(v_base.mean_score, 0) + c_min_gain THEN
        v_regressed := TRUE;
    END IF;

    -- Precondition 3: no kill-criterion firing for this company.
    SELECT count(*) INTO v_firing
        FROM company_eval_kill_criteria
        WHERE company_id = p_company AND enabled = TRUE AND firing = TRUE;

    -- Precondition 4: human-review track record (kills the n=1 trap).
    SELECT
        count(*) FILTER (WHERE status IN ('agree','override')),
        count(*) FILTER (WHERE status = 'override')
        INTO v_reviewed, v_overrides
        FROM company_eval_reviews WHERE company_id = p_company;
    v_override_rate := CASE WHEN v_reviewed > 0
        THEN v_overrides::numeric / v_reviewed ELSE NULL END;

    v_reasons := jsonb_build_object(
        'cross_scorer_version', v_cross_version,
        'cross_dataset', v_cross_dataset,
        'candidate_dataset_hash', v_cand.dataset_content_hash,
        'baseline_dataset_hash', v_base.dataset_content_hash,
        'regressed_vs_baseline', v_regressed,
        'kill_criteria_firing', v_firing,
        'reviews_total', v_reviewed,
        'override_rate', v_override_rate,
        'min_reviews_required', c_min_reviews,
        'max_override_rate', c_max_override
    );

    -- Decision: reject on hard invalidity; hold on any unmet precondition;
    -- promote only when ALL governance preconditions pass.
    IF v_cross_version OR v_cross_dataset THEN
        v_decision := 'reject';  -- comparing across instruments is meaningless
    ELSIF v_regressed THEN
        v_decision := 'reject';
    ELSIF v_firing > 0 THEN
        v_decision := 'hold';    -- a governance alarm is active
    ELSIF v_reviewed < c_min_reviews
          OR COALESCE(v_override_rate, 1) > c_max_override THEN
        v_decision := 'hold';    -- insufficient / untrustworthy human track record
    ELSE
        v_decision := 'promote';
    END IF;

    -- Autonomous-apply eligibility: only if a clean PROMOTE with a real track
    -- record. Even when TRUE the row is still status=proposed in P0 — the gate
    -- records eligibility; it never pulls the trigger.
    v_auto := (v_decision = 'promote'
               AND v_firing = 0
               AND v_reviewed >= c_min_reviews
               AND COALESCE(v_override_rate, 1) <= c_max_override);

    INSERT INTO company_eval_promotions (
        company_id, candidate, baseline_candidate, scorer_version,
        mean_score, baseline_mean, decision, status, autonomous_eligible,
        gate_reasons, decided_by, decided_at
    ) VALUES (
        p_company, p_candidate, p_baseline, v_cand.scorer_version,
        v_cand.mean_score, v_base.mean_score, v_decision, 'proposed', v_auto,
        v_reasons, 'gate', now()
    )
    RETURNING id INTO v_id;

    RETURN v_id;
END;
$$;

COMMENT ON FUNCTION eval_company_promotion_gate(UUID, TEXT, TEXT) IS
    'Deterministic promotion gate over company_eval_runs. Rejects cross-scorer-version AND cross-dataset comparisons (never compare across instruments), rejects regressions, holds on firing kill-criteria or thin/untrustworthy review history. Writes one proposed decision row with structured reasons including both dataset pins.';
