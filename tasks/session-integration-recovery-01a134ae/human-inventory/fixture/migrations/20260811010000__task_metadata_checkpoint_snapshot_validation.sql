-- A replay checkpoint is only a cache of canonical history.  Head identity
-- alone is insufficient: a privileged writer could otherwise insert a
-- forged snapshot at the current event head and have the generic read route
-- return it as trusted state.

CREATE OR REPLACE FUNCTION public.company_current_task_metadata_replay_checkpoint(
    p_company_id UUID,
    p_task_id UUID
) RETURNS TABLE(
    checkpoint_id UUID,
    snapshot JSONB,
    aggregate_version BIGINT,
    deleted BOOLEAN,
    source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head RECORD;
    replay RECORD;
BEGIN
    SELECT candidate.*
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'task_metadata'
       AND candidate.aggregate_id = p_task_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_task_metadata_events AS event
     WHERE event.company_id = p_company_id
       AND event.task_id = p_task_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;

    SELECT replayed.*
      INTO replay
      FROM public.company_replay_task_metadata(p_company_id, p_task_id) AS replayed;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.metadata IS DISTINCT FROM checkpoint.snapshot THEN
        RETURN;
    END IF;

    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    deleted := checkpoint.deleted;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_current_task_metadata_replay_checkpoint(UUID, UUID) FROM PUBLIC;

DO $$
DECLARE
    role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_runtime', 'hsm_company_readonly',
        'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_current_task_metadata_replay_checkpoint(UUID, UUID) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

-- Preserve every existing typed branch and add only the task-metadata route.
-- The marker check makes a re-run idempotent while failing loudly if a future
-- dispatcher changes shape and this migration can no longer be audited.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$    ELSIF p_aggregate_kind = 'workflow_frame' THEN$marker$;
    insertion TEXT := $insertion$    ELSIF p_aggregate_kind = 'task_metadata' THEN
        RETURN QUERY
        SELECT current_task.checkpoint_id,
               current_task.snapshot,
               current_task.aggregate_version,
               current_task.deleted,
               current_task.source_event_id
          FROM public.company_current_task_metadata_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_task;
        RETURN;
$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_current_replay_checkpoint(uuid, text, uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_current_task_metadata_replay_checkpoint%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION
                'cannot locate generic replay checkpoint dispatcher insertion point';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

COMMENT ON FUNCTION public.company_current_task_metadata_replay_checkpoint(UUID, UUID) IS
    'Returns a task-metadata checkpoint only when its head identity and normalized replay snapshot agree.';
