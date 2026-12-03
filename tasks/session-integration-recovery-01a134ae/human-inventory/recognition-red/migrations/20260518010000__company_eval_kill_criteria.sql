-- Per-company kill-criteria governance store (Productization Phase 3).
--
-- A kill-criterion is a FALSIFIABLE, pre-registered condition that auto-flags a
-- promoted change / scorer / pipeline as suspect — the operationalization of
-- the session's governance rule: "every promoted insight carries a kill-
-- criterion; a pattern that cannot state what would falsify it is unprunable."
--
-- Criteria are evaluated in-DB against company_eval_runs (the run-history
-- spine). A criterion FIRES when the most recent `window_n` runs (optionally
-- scoped to one scorer_version — governance: never compare across instruments)
-- ALL breach `metric <comparator> threshold`. Consecutive-breach is the
-- least-noisy signal and matches the documented kill-criteria patterns.

CREATE TABLE IF NOT EXISTS company_eval_kill_criteria (
    id                 UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    label              TEXT         NOT NULL,
    description        TEXT,
    metric             TEXT         NOT NULL,
    comparator         TEXT         NOT NULL,
    threshold          NUMERIC      NOT NULL,
    window_n           INT          NOT NULL DEFAULT 1,
    scorer_version     TEXT,                                  -- NULL = any; else only runs at this sha
    action             TEXT,                                  -- human instruction on fire ("revert Gate 3")
    enabled            BOOL         NOT NULL DEFAULT TRUE,
    firing             BOOL         NOT NULL DEFAULT FALSE,
    last_evaluated_at  TIMESTAMPTZ,
    last_fired_at      TIMESTAMPTZ,
    created_at         TIMESTAMPTZ  NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ  NOT NULL DEFAULT now(),
    UNIQUE (company_id, label),
    CONSTRAINT ck_kill_metric     CHECK (metric IN ('mean_score', 'finalize_rate', 'error_rate')),
    CONSTRAINT ck_kill_comparator CHECK (comparator IN ('lt', 'lte', 'gt', 'gte')),
    CONSTRAINT ck_kill_window     CHECK (window_n > 0)
);

COMMENT ON TABLE company_eval_kill_criteria IS
    'Pre-registered falsifiable conditions evaluated against company_eval_runs. Fires when the last window_n runs (optionally one scorer_version) all breach metric<comparator>threshold.';

CREATE INDEX IF NOT EXISTS idx_company_eval_kill_company
    ON company_eval_kill_criteria (company_id, enabled);

-- In-DB evaluator: recompute `firing` for every enabled criterion of a
-- company. Called by the scheduler after recording a run and by the
-- governance endpoint. Static SQL (no dynamic) — metric/comparator resolved
-- via CASE. Returns the number of criteria currently firing.
CREATE OR REPLACE FUNCTION eval_company_kill_criteria(p_company UUID)
RETURNS INT
LANGUAGE plpgsql
AS $$
DECLARE
    c        company_eval_kill_criteria%ROWTYPE;
    v_total  INT;
    v_breach INT;
    v_firing BOOLEAN;
    v_count  INT := 0;
BEGIN
    FOR c IN
        SELECT * FROM company_eval_kill_criteria
        WHERE company_id = p_company AND enabled = TRUE
    LOOP
        WITH w AS (
            SELECT
                CASE c.metric
                    WHEN 'mean_score'    THEN r.mean_score
                    WHEN 'finalize_rate' THEN r.finalize_rate
                    WHEN 'error_rate'    THEN r.error_rate
                END AS val
            FROM company_eval_runs r
            WHERE r.company_id = p_company
              AND (c.scorer_version IS NULL OR r.scorer_version = c.scorer_version)
            ORDER BY r.finished_at DESC
            LIMIT c.window_n
        )
        SELECT
            count(*),
            count(*) FILTER (WHERE
                CASE c.comparator
                    WHEN 'lt'  THEN val <  c.threshold
                    WHEN 'lte' THEN val <= c.threshold
                    WHEN 'gt'  THEN val >  c.threshold
                    WHEN 'gte' THEN val >= c.threshold
                END
            )
        INTO v_total, v_breach
        FROM w;

        -- Need a full window of in-scope runs, all breaching. A NULL metric
        -- value never counts as a breach (conservative — won't false-fire).
        v_firing := (v_total = c.window_n AND v_breach = c.window_n AND v_total > 0);

        UPDATE company_eval_kill_criteria
        SET firing            = v_firing,
            last_evaluated_at = now(),
            last_fired_at     = CASE WHEN v_firing THEN now() ELSE last_fired_at END,
            updated_at        = now()
        WHERE id = c.id;

        IF v_firing THEN
            v_count := v_count + 1;
        END IF;
    END LOOP;

    RETURN v_count;
END;
$$;
