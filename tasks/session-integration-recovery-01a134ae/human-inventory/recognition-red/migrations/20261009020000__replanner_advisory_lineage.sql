-- Preserve capability enforcement: only provenance-bound internal lineage is advisory.
SELECT set_config('hsm.task_event_actor', 'migration:20261009020000', true);
SELECT set_config('hsm.task_event_reason', 'classify trusted replanner lineage markers as advisory', true);
SELECT set_config('hsm.task_event_source_revision', '20261009020000__replanner_advisory_lineage', true);

WITH normalized AS (
    SELECT t.id, jsonb_agg(
        CASE WHEN NOT (r.value ? 'role') AND (
            (r.value->>'kind' = 'replanner' AND r.value->>'ref' = 'replan_proposal'
             AND EXISTS (
                 SELECT 1 FROM public.task_events e
                 WHERE e.task_id = t.id AND e.company_id = t.company_id
                   AND e.event_type = 'recovery_proposal_created'
                   AND e.payload->>'schema' = 'company_os.recovery_proposal_event.v1'
                   AND e.payload->>'proposal_task_id' = t.id::text
                   AND e.payload->>'failed_task_id' = t.parent_task_id::text
             ))
            OR EXISTS (
                SELECT 1 FROM public.governance_events g
                WHERE g.company_id = t.company_id AND g.origin = 'system'
                  AND g.action = 'authored_replan_redecompose_applied'
                  AND g.payload#>>'{result,replacement_task_id}' = t.id::text
                  AND (
                      (r.value->>'kind' = 'replanner' AND r.value->>'ref' = 'redecompose_replacement')
                      OR (r.value->>'kind' = 'replaces_task'
                          AND r.value->>'ref' = g.payload#>>'{result,failed_task_id}')
                  )
            )
        ) THEN r.value || '{"role":"advisory"}'::jsonb ELSE r.value END
        ORDER BY r.ordinality
    ) AS capability_refs
    FROM public.tasks t
    CROSS JOIN LATERAL jsonb_array_elements(t.capability_refs) WITH ORDINALITY r(value, ordinality)
    GROUP BY t.id
)
UPDATE public.tasks t
SET capability_refs = n.capability_refs
FROM normalized n
WHERE t.id = n.id AND t.capability_refs IS DISTINCT FROM n.capability_refs;
