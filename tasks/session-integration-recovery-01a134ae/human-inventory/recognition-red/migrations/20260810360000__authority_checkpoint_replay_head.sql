-- Authority v2 events carry their safe snapshots in event_payload and leave
-- the legacy snapshot column NULL.  Current checkpoint reads must compare the
-- disposable cache with normalized replay output, never with the raw event
-- envelope, or a valid v2 checkpoint appears stale immediately after it is
-- recorded.

CREATE OR REPLACE FUNCTION public.company_current_authority_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head RECORD;
    replay RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT candidate.* INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = p_aggregate_kind
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;

    -- Normalize every schema version through the canonical reducer.  v2
    -- authority rows intentionally have NULL in the legacy snapshot column,
    -- so comparing against head.snapshot would reject a valid cache.
    SELECT replay_row.*
      INTO replay
      FROM public.company_replay_authority(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS replay_row;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.snapshot IS DISTINCT FROM checkpoint.snapshot
       OR NOT public.company_replay_snapshot_identity_matches(
           checkpoint.snapshot, p_company_id, p_aggregate_id, 'id'
       )
       OR (
           checkpoint.snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, checkpoint.snapshot
           )
       ) THEN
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

COMMENT ON FUNCTION public.company_current_authority_replay_checkpoint(UUID, TEXT, UUID) IS
    'Returns an authority checkpoint only when its identity and snapshot match normalized canonical replay, including v2 event_payload upcasts.';
