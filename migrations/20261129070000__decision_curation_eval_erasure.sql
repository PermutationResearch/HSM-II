-- Curated reusable decisions enter the canonical eval pack. During company
-- erasure that pack disappears with its company; instrument logging must not
-- insert a new tenant row after the parent has gone. Ordinary case mutations
-- retain the complete existing logging and quality-bound invalidation behavior.
CREATE OR REPLACE FUNCTION public.company_eval_instrument_change_log()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_company   UUID := COALESCE(NEW.company_id, OLD.company_id);
    v_current   TEXT;
    v_previous  TEXT;
    v_bounds    JSONB;
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF public.company_erasure_cascade_permits(OLD.company_id) THEN
            RETURN NULL;
        END IF;
    END IF;

    v_current := public.company_eval_dataset_content_hash(v_company);

    SELECT l.dataset_content_hash
      INTO v_previous
      FROM public.company_eval_instrument_log l
     WHERE l.company_id = v_company
     ORDER BY l.changed_at DESC, l.id DESC
     LIMIT 1;

    -- Unchanged, or a later row of the same statement already logged it.
    IF v_previous IS NOT DISTINCT FROM v_current THEN
        RETURN NULL;
    END IF;

    -- What this edit just took out of enforcement.
    SELECT COALESCE(jsonb_agg(b), '[]'::jsonb)
      INTO v_bounds
      FROM (
        SELECT DISTINCT ON (r.metric, r.metric_key)
               jsonb_build_object(
                   'metric', r.metric,
                   'metric_key', r.metric_key,
                   'bound_value', r.bound_value,
                   'established_at', r.created_at
               ) AS b
          FROM public.company_quality_ratchet r
         WHERE r.company_id = v_company
           AND r.dataset_content_hash = v_previous
         ORDER BY r.metric, r.metric_key, r.created_at DESC, r.id DESC
      ) s;

    INSERT INTO public.company_eval_instrument_log
        (company_id, dataset_content_hash, previous_hash, invalidated_bounds)
    VALUES (v_company, v_current, v_previous, v_bounds);

    INSERT INTO public.governance_events
        (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
    VALUES (
        v_company,
        'eval_instrument',
        'eval_instrument_changed',
        'eval_dataset',
        v_current,
        jsonb_build_object(
            'previous_hash', v_previous,
            'dataset_content_hash', v_current,
            'invalidated_bounds', v_bounds,
            'note', 'Eval-pack content changed. Kill-criteria windows reset and every quality bound established on the previous instrument is now unverified; re-run the evals before treating any gate result as evidence.'
        ),
        CASE WHEN jsonb_array_length(v_bounds) > 0 THEN 'warn' ELSE 'info' END,
        'system'
    );

    RETURN NULL;
END
$$;
