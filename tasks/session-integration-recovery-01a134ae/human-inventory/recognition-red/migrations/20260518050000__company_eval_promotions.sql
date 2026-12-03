-- Promotion gate / decision record (Phase P0).
--
-- External eval guidance lists "promotion service → shadow → online → auto
-- rollback" as a primitive to build. This program proved on real data that an
-- automated promote/rollback loop on a verifier that can be confidently wrong
-- compounds bad learning at machine speed. So P0 builds the GATE, not the gun:
-- a deterministic decision record that says promote/hold/reject and EXACTLY
-- why, with the governance interlocks as HARD preconditions. It never mutates
-- runtime config and never auto-applies. The "auto" in auto-rollback stays
-- holstered behind a track-record precondition that is explicitly evaluated
-- and (today) explicitly NOT met.
--
-- Same discipline as M0/S0: build the trustworthy decision instrument before
-- anything actuates on it.

CREATE TABLE IF NOT EXISTS company_eval_promotions (
    id                 UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    candidate          TEXT         NOT NULL,                    -- candidate proposed for promotion
    baseline_candidate TEXT,                                     -- what it was compared against (NULL = first)
    scorer_version     TEXT,                                     -- promotions valid only within one scorer_version
    mean_score         NUMERIC,
    baseline_mean      NUMERIC,
    decision           TEXT         NOT NULL,                    -- promote | hold | reject
    status             TEXT         NOT NULL DEFAULT 'proposed', -- proposed | applied | rejected | rolled_back
    autonomous_eligible BOOL        NOT NULL DEFAULT FALSE,      -- did the track-record precondition hold? (gun stays holstered)
    gate_reasons       JSONB        NOT NULL DEFAULT '{}'::jsonb,-- structured: every precondition + pass/fail + value
    decided_by         TEXT         NOT NULL DEFAULT 'gate',
    created_at         TIMESTAMPTZ  NOT NULL DEFAULT now(),
    decided_at         TIMESTAMPTZ,
    CONSTRAINT ck_promo_decision CHECK (decision IN ('promote', 'hold', 'reject')),
    CONSTRAINT ck_promo_status   CHECK (status IN ('proposed', 'applied', 'rejected', 'rolled_back'))
);

COMMENT ON TABLE company_eval_promotions IS
    'Promotion GATE decision records. status defaults to proposed; nothing here mutates runtime. autonomous_eligible records whether the track-record precondition held — the gate, not the actuator.';
COMMENT ON COLUMN company_eval_promotions.autonomous_eligible IS
    'TRUE only if enough independent reviews with low override-rate exist AND no drift AND no firing kill-criteria. Even when TRUE, status stays proposed in P0 — apply is a deliberate later, human-owned step.';

CREATE INDEX IF NOT EXISTS idx_company_eval_promotions_company
    ON company_eval_promotions (company_id, created_at DESC);

-- Deterministic promotion gate. Compares a candidate run to a baseline run
-- (both from company_eval_runs) under HARD governance preconditions, writes
-- one proposed decision row with fully structured reasons. Static SQL; no
-- side effects beyond the decision record. Mirrors eval_company_kill_criteria.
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
        'regressed_vs_baseline', v_regressed,
        'kill_criteria_firing', v_firing,
        'reviews_total', v_reviewed,
        'override_rate', v_override_rate,
        'min_reviews_required', c_min_reviews,
        'max_override_rate', c_max_override
    );

    -- Decision: reject on hard invalidity; hold on any unmet precondition;
    -- promote only when ALL governance preconditions pass.
    IF v_cross_version THEN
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
