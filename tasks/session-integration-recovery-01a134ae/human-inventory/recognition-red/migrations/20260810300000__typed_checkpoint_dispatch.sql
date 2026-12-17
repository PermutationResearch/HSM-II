-- Expose the dedicated workflow-frame and run-fork checkpoint lanes through
-- the shared replay/checkpoint API.  Their storage and repair receipts remain
-- typed because those aggregates have different projection identities, but a
-- caller should not need to know which cache table implements the contract.

ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v16;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v16;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v16;

-- The original run-fork helper used unqualified `aggregate_version` in its
-- event-head SELECTs.  Because that name is also an OUT parameter, PostgreSQL
-- resolves the reference as ambiguous when the shared API asks for the
-- current checkpoint.  Keep the typed API but qualify every event column.
CREATE OR REPLACE FUNCTION public.company_current_run_fork_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID,
    snapshot JSONB,
    aggregate_version BIGINT,
    source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head_version BIGINT;
    head_event_id UUID;
BEGIN
    SELECT stored.*
      INTO checkpoint
      FROM public.company_run_fork_replay_checkpoints AS stored
     WHERE stored.company_id = p_company_id
       AND stored.aggregate_kind = p_aggregate_kind
       AND stored.aggregate_id = p_aggregate_id
     ORDER BY stored.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    IF p_aggregate_kind = 'run_fork' THEN
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_run_fork_events AS event
         WHERE event.company_id = p_company_id
           AND event.fork_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSIF p_aggregate_kind = 'run_fork_branch' THEN
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_run_fork_branch_events AS event
         WHERE event.company_id = p_company_id
           AND event.branch_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSIF p_aggregate_kind = 'run_fork_branch_execution_intent' THEN
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_run_fork_branch_execution_intent_events AS event
         WHERE event.company_id = p_company_id
           AND event.intent_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSIF p_aggregate_kind = 'active_model' THEN
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_active_model_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSE
        RAISE EXCEPTION 'unsupported run-fork aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    IF checkpoint.aggregate_version IS DISTINCT FROM head_version
       OR checkpoint.source_event_id IS DISTINCT FROM head_event_id THEN
        RETURN;
    END IF;
    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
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
BEGIN
    IF p_aggregate_kind = 'workflow_frame' THEN
        RETURN QUERY
        SELECT current_frame.checkpoint_id,
               current_frame.snapshot,
               current_frame.aggregate_version,
               FALSE::BOOLEAN,
               current_frame.source_event_id
          FROM public.company_current_workflow_frame_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_frame;
        RETURN;
    ELSIF p_aggregate_kind IN (
        'run_fork',
        'run_fork_branch',
        'run_fork_branch_execution_intent',
        'active_model'
    ) THEN
        IF p_aggregate_kind = 'active_model'
           AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN QUERY
        SELECT current_fork.checkpoint_id,
               current_fork.snapshot,
               current_fork.aggregate_version,
               FALSE::BOOLEAN,
               current_fork.source_event_id
          FROM public.company_current_run_fork_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS current_fork;
        RETURN;
    END IF;

    RETURN QUERY
    SELECT legacy.checkpoint_id,
           legacy.snapshot,
           legacy.aggregate_version,
           legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v16(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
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
DECLARE
    current_checkpoint RECORD;
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'workflow_frame' THEN
        -- The typed caches key both the aggregate version and request id.
        -- A second request at the same current head cannot insert another row
        -- (the version uniqueness constraint is intentional), so return the
        -- existing valid cache entry just as the legacy generic API does.
        SELECT typed_current.*
          INTO current_checkpoint
          FROM public.company_current_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS typed_current;
        IF FOUND THEN
            RETURN jsonb_build_object(
                'checkpoint_id', current_checkpoint.checkpoint_id,
                'aggregate_version', current_checkpoint.aggregate_version,
                'snapshot', current_checkpoint.snapshot,
                'deleted', current_checkpoint.deleted,
                'idempotent', FALSE
            );
        END IF;
        RETURN public.company_record_workflow_frame_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind IN (
        'run_fork',
        'run_fork_branch',
        'run_fork_branch_execution_intent',
        'active_model'
    ) THEN
        IF p_aggregate_kind = 'active_model'
           AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        SELECT typed_current.*
          INTO current_checkpoint
          FROM public.company_current_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS typed_current;
        IF FOUND THEN
            RETURN jsonb_build_object(
                'checkpoint_id', current_checkpoint.checkpoint_id,
                'aggregate_version', current_checkpoint.aggregate_version,
                'snapshot', current_checkpoint.snapshot,
                'deleted', current_checkpoint.deleted,
                'idempotent', FALSE
            );
        END IF;
        RETURN public.company_record_run_fork_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;

    RETURN public.company_record_replay_checkpoint_legacy_v16(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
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
    IF p_aggregate_kind = 'workflow_frame' THEN
        RETURN public.company_rebuild_workflow_frame(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork' THEN
        RETURN public.company_rebuild_run_fork(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork_branch' THEN
        RETURN public.company_rebuild_run_fork_branch(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork_branch_execution_intent' THEN
        RETURN public.company_rebuild_run_fork_branch_execution_intent(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'active_model' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model repair aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_rebuild_active_model(p_company_id, p_request_id);
    END IF;

    RETURN public.company_rebuild_projection_legacy_v16(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) IS
    'Returns a current replay checkpoint through the generic API; typed workflow-frame and run-fork caches are dispatched without flattening their storage contracts.';
COMMENT ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) IS
    'Admin-only append of a replay checkpoint; typed workflow-frame and run-fork lanes are dispatched through their dedicated immutable caches.';
COMMENT ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only projection repair dispatcher; canonical event history remains the source and typed aggregate repair receipts remain append-only.';
