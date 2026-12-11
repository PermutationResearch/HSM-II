-- Dataset-scoped kill criteria (bead hsm-governance-dataset-scoped-comparisons-f12).
--
-- company_eval_runs.dataset_content_hash (20260730000000) pins what a run
-- scored. This migration makes the kill-criteria evaluator USE the pin: the
-- dataset is an instrument, and the existing scorer_version rule ("never
-- compare across instruments") applies to it identically. A criterion's
-- window now only admits runs whose pin matches the company's CURRENT
-- dataset hash — breaches measured on an edited-away pack set are not
-- evidence about the current one.
--
-- Deliberate consequences (both conservative, fewer false fires):
--   * Legacy rows (NULL pin) never match and fall out of windows.
--   * Editing packs resets every window: a criterion needs a full window of
--     fresh-dataset runs before it can fire again. A previously-firing
--     criterion flips to not-firing until that window refills.

CREATE OR REPLACE FUNCTION eval_company_kill_criteria(p_company UUID)
RETURNS INT
LANGUAGE plpgsql
AS $$
DECLARE
    c         company_eval_kill_criteria%ROWTYPE;
    v_dataset TEXT;
    v_total   INT;
    v_breach  INT;
    v_firing  BOOLEAN;
    v_count   INT := 0;
BEGIN
    -- The current instrument. Never NULL (an empty pack set hashes '[]').
    v_dataset := company_eval_dataset_content_hash(p_company);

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
              AND r.dataset_content_hash = v_dataset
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

COMMENT ON FUNCTION eval_company_kill_criteria(UUID) IS
    'Evaluates every enabled kill-criterion for a company against company_eval_runs. Windows are scoped to the criterion''s scorer_version (when set) AND to runs pinned to the company''s current dataset hash — never compare across instruments. Returns the number of criteria firing.';
