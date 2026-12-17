-- Serialize privileged replay/checkpoint work with the same aggregate locks
-- used by the hot projection triggers.  The event ledger remains canonical;
-- this lock only prevents a disposable projection repair from writing a
-- snapshot older than the head it replayed.

CREATE OR REPLACE FUNCTION public.company_lock_run_replay_target(
    p_company_id UUID,
    p_run_id UUID
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    head_event_id UUID;
BEGIN
    -- Projection updates acquire this row lock before their BEFORE UPDATE
    -- trigger appends the event.  Taking it first gives writers and repairs a
    -- single lock order and avoids a repair/event-trigger deadlock.
    PERFORM 1
      FROM public.agent_runs_stored AS run
     WHERE run.company_id = p_company_id
       AND run.id = p_run_id
     FOR UPDATE;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('run:' || p_run_id::TEXT)
    );

    SELECT event.id
      INTO head_event_id
      FROM public.company_run_lifecycle_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF head_event_id IS NULL THEN
        RAISE EXCEPTION 'run lifecycle history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_lock_task_run_snapshot_replay_target(
    p_company_id UUID,
    p_task_id UUID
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
      FROM public.task_run_snapshots AS snapshot
     WHERE snapshot.company_id = p_company_id
       AND snapshot.task_id = p_task_id
     FOR UPDATE;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('task_run_snapshot:' || p_task_id::TEXT)
    );

    SELECT event.id
      INTO head_event_id
      FROM public.company_task_run_snapshot_events AS event
     WHERE event.company_id = p_company_id
       AND event.task_id = p_task_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF head_event_id IS NULL THEN
        RAISE EXCEPTION 'task-run snapshot history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
END
$$;

-- Keep the identity-validating implementations as private implementation
-- helpers, then put the serialization boundary at the stable public entry
-- points used by company_rebuild_projection/company_record_replay_checkpoint.
ALTER FUNCTION public.company_record_run_replay_checkpoint(UUID, UUID, UUID)
    RENAME TO company_record_run_replay_checkpoint_identity_v1;
ALTER FUNCTION public.company_rebuild_run_projection(UUID, UUID, UUID)
    RENAME TO company_rebuild_run_projection_identity_v1;
ALTER FUNCTION public.company_record_task_run_snapshot_replay_checkpoint(UUID, UUID, UUID)
    RENAME TO company_record_task_run_snapshot_replay_checkpoint_identity_v1;
ALTER FUNCTION public.company_rebuild_task_run_snapshot_projection(UUID, UUID, UUID)
    RENAME TO company_rebuild_task_run_snapshot_projection_identity_v1;

CREATE OR REPLACE FUNCTION public.company_record_run_replay_checkpoint(
    p_company_id UUID,
    p_run_id UUID,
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
    PERFORM public.company_lock_run_replay_target(p_company_id, p_run_id);
    RETURN public.company_record_run_replay_checkpoint_identity_v1(
        p_company_id, p_run_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_run_projection(
    p_company_id UUID,
    p_run_id UUID,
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
    PERFORM public.company_lock_run_replay_target(p_company_id, p_run_id);
    RETURN public.company_rebuild_run_projection_identity_v1(
        p_company_id, p_run_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_task_run_snapshot_replay_checkpoint(
    p_company_id UUID,
    p_task_id UUID,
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
    PERFORM public.company_lock_task_run_snapshot_replay_target(
        p_company_id, p_task_id
    );
    RETURN public.company_record_task_run_snapshot_replay_checkpoint_identity_v1(
        p_company_id, p_task_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_task_run_snapshot_projection(
    p_company_id UUID,
    p_task_id UUID,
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
    PERFORM public.company_lock_task_run_snapshot_replay_target(
        p_company_id, p_task_id
    );
    RETURN public.company_rebuild_task_run_snapshot_projection_identity_v1(
        p_company_id, p_task_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_lock_run_replay_target(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_lock_task_run_snapshot_replay_target(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_run_replay_checkpoint_identity_v1(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_run_projection_identity_v1(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_task_run_snapshot_replay_checkpoint_identity_v1(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_task_run_snapshot_projection_identity_v1(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_run_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_run_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_task_run_snapshot_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_task_run_snapshot_projection(UUID, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_run_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_run_projection(UUID, UUID, UUID),
            public.company_record_task_run_snapshot_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_task_run_snapshot_projection(UUID, UUID, UUID)
            TO hsm_admin;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_lock_run_replay_target(UUID, UUID) IS
    'Locks the run projection, aggregate advisory key, and canonical event head before replay/repair.';
COMMENT ON FUNCTION public.company_lock_task_run_snapshot_replay_target(UUID, UUID) IS
    'Locks the task-run snapshot projection, aggregate advisory key, and canonical event head before replay/repair.';
COMMENT ON FUNCTION public.company_rebuild_run_projection(UUID, UUID, UUID) IS
    'Admin-only run projection rebuild serialized against the canonical event head.';
COMMENT ON FUNCTION public.company_rebuild_task_run_snapshot_projection(UUID, UUID, UUID) IS
    'Admin-only task-run snapshot projection rebuild serialized against the canonical event head.';
