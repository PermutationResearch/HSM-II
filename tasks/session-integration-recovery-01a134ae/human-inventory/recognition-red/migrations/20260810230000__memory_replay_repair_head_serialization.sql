-- Serialize memory-entry and memory-edge replay checkpoints/repairs with
-- their disposable projection row and canonical event head.  Memory event
-- rows remain the authority; this closes the window in which a repair could
-- replay version N and overwrite a version-N+1 projection appended by a
-- concurrent writer.

CREATE OR REPLACE FUNCTION public.company_lock_memory_entry_replay_target(
    p_company_id UUID,
    p_memory_id UUID
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    head_event_id UUID;
BEGIN
    PERFORM 1
      FROM public.company_memory_entries_stored AS memory
     WHERE memory.company_id = p_company_id
       AND memory.id = p_memory_id
     FOR UPDATE;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('memory_entry:' || p_memory_id::TEXT)
    );

    SELECT event.id
      INTO head_event_id
      FROM public.company_memory_entry_events AS event
     WHERE event.company_id = p_company_id
       AND event.memory_id = p_memory_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF head_event_id IS NULL THEN
        RAISE EXCEPTION 'memory entry history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_lock_memory_edge_replay_target(
    p_company_id UUID,
    p_edge_id UUID
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    head_event_id UUID;
BEGIN
    PERFORM 1
      FROM public.memory_edges AS edge
     WHERE edge.company_id = p_company_id
       AND edge.id = p_edge_id
     FOR UPDATE;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('memory_edge:' || p_edge_id::TEXT)
    );

    SELECT event.id
      INTO head_event_id
      FROM public.company_memory_edge_events AS event
     WHERE event.company_id = p_company_id
       AND event.edge_id = p_edge_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF head_event_id IS NULL THEN
        RAISE EXCEPTION 'memory edge history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
END
$$;

ALTER FUNCTION public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_memory_replay_checkpoint_unserialized_v1;
ALTER FUNCTION public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_memory_projection_unserialized_v1;

CREATE OR REPLACE FUNCTION public.company_record_memory_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'memory_entry' THEN
        PERFORM public.company_lock_memory_entry_replay_target(
            p_company_id, p_aggregate_id
        );
    ELSIF p_aggregate_kind = 'memory_edge' THEN
        PERFORM public.company_lock_memory_edge_replay_target(
            p_company_id, p_aggregate_id
        );
    END IF;
    RETURN public.company_record_memory_replay_checkpoint_unserialized_v1(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_memory_projection(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'memory_entry' THEN
        PERFORM public.company_lock_memory_entry_replay_target(
            p_company_id, p_aggregate_id
        );
    ELSIF p_aggregate_kind = 'memory_edge' THEN
        PERFORM public.company_lock_memory_edge_replay_target(
            p_company_id, p_aggregate_id
        );
    END IF;
    RETURN public.company_rebuild_memory_projection_unserialized_v1(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_lock_memory_entry_replay_target(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_lock_memory_edge_replay_target(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_memory_replay_checkpoint_unserialized_v1(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_memory_projection_unserialized_v1(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_lock_memory_entry_replay_target(UUID, UUID) IS
    'Locks the memory-entry projection, aggregate advisory key, and canonical event head before replay/repair.';
COMMENT ON FUNCTION public.company_lock_memory_edge_replay_target(UUID, UUID) IS
    'Locks the memory-edge projection, aggregate advisory key, and canonical event head before replay/repair.';
COMMENT ON FUNCTION public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only memory replay repair serialized against the canonical event head.';
