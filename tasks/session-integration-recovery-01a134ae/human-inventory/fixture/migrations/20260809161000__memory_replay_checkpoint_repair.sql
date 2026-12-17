-- Extend replay caches and privileged projection repair to memory entries and
-- memory edges.  The JSON snapshots are complete row images; repair therefore
-- rebuilds the retention-backed projections without inventing business events.

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge'
    ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge'
    ));

-- A memory-entry repair may write the unfiltered base table, including a row
-- outside the retention view.  The ordinary edge tenancy guard must therefore
-- yield only for the same admin-bound, transaction-local repair capability;
-- the repair function validates both endpoint companies against the base table
-- before it inserts an edge.
CREATE OR REPLACE FUNCTION public.check_memory_edge_tenant()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    from_cid UUID;
    to_cid UUID;
BEGIN
    IF public.company_projection_rebuild_authorized('memory_edge') THEN
        RETURN NEW;
    END IF;
    SELECT memory.company_id
      INTO from_cid
      FROM public.company_memory_entries AS memory
     WHERE memory.id = NEW.from_memory_id;
    SELECT memory.company_id
      INTO to_cid
      FROM public.company_memory_entries AS memory
     WHERE memory.id = NEW.to_memory_id;
    IF from_cid IS DISTINCT FROM to_cid
       OR from_cid IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION
            'memory_edges: tenant mismatch — from=% to=% edge=%',
            from_cid, to_cid, NEW.company_id;
    END IF;
    RETURN NEW;
END
$$;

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
DECLARE
    existing RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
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
    IF p_aggregate_kind NOT IN ('memory_entry', 'memory_edge') THEN
        RAISE EXCEPTION 'unsupported memory replay checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id,
            'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id,
            'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted,
            'snapshot', existing.snapshot,
            'idempotent', TRUE
        );
    END IF;

    IF p_aggregate_kind = 'memory_entry' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_memory_entry(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id
          INTO source_event_id
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
           AND event.memory_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_memory_edge(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id
          INTO source_event_id
          FROM public.company_memory_edge_events AS event
         WHERE event.company_id = p_company_id
           AND event.edge_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    END IF;

    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint memory aggregate without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.*
          INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = p_aggregate_kind
           AND checkpoint.aggregate_id = p_aggregate_id
           AND checkpoint.aggregate_version = replay_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_snapshot
           OR existing.deleted IS DISTINCT FROM replay_deleted THEN
            RAISE EXCEPTION 'checkpoint version already belongs to a different replay'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    RETURN jsonb_build_object(
        'checkpoint_id', existing.id,
        'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id,
        'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted,
        'snapshot', existing.snapshot,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_memory_replay_checkpoint(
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
DECLARE
    v_checkpoint RECORD;
    head_version BIGINT;
    head_event_id UUID;
BEGIN
    IF p_aggregate_kind NOT IN ('memory_entry', 'memory_edge') THEN
        RAISE EXCEPTION 'unsupported memory replay checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT checkpoint.id,
           checkpoint.snapshot,
           checkpoint.aggregate_version,
           checkpoint.deleted,
           checkpoint.source_event_id
      INTO v_checkpoint
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    IF p_aggregate_kind = 'memory_entry' THEN
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
           AND event.memory_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSE
        SELECT event.aggregate_version, event.id
          INTO head_version, head_event_id
          FROM public.company_memory_edge_events AS event
         WHERE event.company_id = p_company_id
           AND event.edge_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    END IF;

    IF head_version IS NULL
       OR v_checkpoint.aggregate_version IS DISTINCT FROM head_version
       OR v_checkpoint.source_event_id IS DISTINCT FROM head_event_id THEN
        RETURN;
    END IF;

    checkpoint_id := v_checkpoint.id;
    snapshot := v_checkpoint.snapshot;
    aggregate_version := v_checkpoint.aggregate_version;
    deleted := v_checkpoint.deleted;
    source_event_id := v_checkpoint.source_event_id;
    RETURN NEXT;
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
DECLARE
    existing_receipt RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
    projection_exists BOOLEAN;
    repaired_entry public.company_memory_entries_stored%ROWTYPE;
    repaired_edge public.memory_edges%ROWTYPE;
    set_clause TEXT;
    result JSONB;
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
    IF p_aggregate_kind NOT IN ('memory_entry', 'memory_edge') THEN
        RAISE EXCEPTION 'unsupported memory projection repair kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id,
            'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id,
            'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted,
            'result', existing_receipt.result,
            'idempotent', TRUE
        );
    END IF;

    IF p_aggregate_kind = 'memory_entry' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_memory_entry(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id
          INTO source_event_id
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
           AND event.memory_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_memory_edge(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id
          INTO source_event_id
          FROM public.company_memory_edge_events AS event
         WHERE event.company_id = p_company_id
           AND event.edge_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC
         LIMIT 1;
    END IF;

    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair memory aggregate without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    IF p_aggregate_kind = 'memory_entry' THEN
        SELECT EXISTS (
            SELECT 1
              FROM public.company_memory_entries_stored AS memory
             WHERE memory.company_id = p_company_id
               AND memory.id = p_aggregate_id
        ) INTO projection_exists;
        PERFORM set_config('hsm.projection_rebuild_kind', 'memory_entry', TRUE);

        IF replay_deleted THEN
            -- A delete cascades to memory_edges.  Requiring those dependent
            -- projections to be repaired first keeps this aggregate repair
            -- projection-only and prevents a synthetic edge tombstone.
            IF EXISTS (
                SELECT 1
                  FROM public.memory_edges AS edge
                 WHERE edge.company_id = p_company_id
                   AND (edge.from_memory_id = p_aggregate_id
                        OR edge.to_memory_id = p_aggregate_id)
            ) THEN
                RAISE EXCEPTION
                    'memory entry repair requires dependent edge projections to be repaired first'
                    USING ERRCODE = 'check_violation';
            END IF;
            DELETE FROM public.company_memory_entries_stored
             WHERE company_id = p_company_id
               AND id = p_aggregate_id;
        ELSE
            SELECT *
              INTO repaired_entry
              FROM jsonb_populate_record(
                  NULL::public.company_memory_entries_stored,
                  replay_snapshot
              );
            IF repaired_entry.id IS DISTINCT FROM p_aggregate_id
               OR repaired_entry.company_id IS DISTINCT FROM p_company_id THEN
                RAISE EXCEPTION 'memory entry replay snapshot identity mismatch'
                    USING ERRCODE = 'check_violation';
            END IF;
            SELECT string_agg(
                       format('%1$I = repaired.%1$I', attribute.attname),
                       ', ' ORDER BY attribute.attnum
                   )
              INTO set_clause
              FROM pg_attribute AS attribute
             WHERE attribute.attrelid = 'public.company_memory_entries_stored'::regclass
               AND attribute.attnum > 0
               AND NOT attribute.attisdropped
               AND attribute.attgenerated = '';
            IF projection_exists THEN
                EXECUTE format(
                    'UPDATE public.company_memory_entries_stored AS target SET %s '
                    'FROM jsonb_populate_record(NULL::public.company_memory_entries_stored, $1) '
                    'AS repaired WHERE target.company_id = $2 AND target.id = $3',
                    set_clause
                ) USING replay_snapshot, p_company_id, p_aggregate_id;
            ELSE
                EXECUTE
                    'INSERT INTO public.company_memory_entries_stored '
                    'SELECT repaired.* '
                    'FROM jsonb_populate_record('
                    'NULL::public.company_memory_entries_stored, $1) AS repaired'
                    USING replay_snapshot;
            END IF;
        END IF;
    ELSE
        SELECT EXISTS (
            SELECT 1
              FROM public.memory_edges AS edge
             WHERE edge.company_id = p_company_id
               AND edge.id = p_aggregate_id
        ) INTO projection_exists;
        PERFORM set_config('hsm.projection_rebuild_kind', 'memory_edge', TRUE);

        IF replay_deleted THEN
            DELETE FROM public.memory_edges
             WHERE company_id = p_company_id
               AND id = p_aggregate_id;
        ELSE
            SELECT *
              INTO repaired_edge
              FROM jsonb_populate_record(
                  NULL::public.memory_edges,
                  replay_snapshot
              );
            IF repaired_edge.id IS DISTINCT FROM p_aggregate_id
               OR repaired_edge.company_id IS DISTINCT FROM p_company_id THEN
                RAISE EXCEPTION 'memory edge replay snapshot identity mismatch'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF NOT EXISTS (
                SELECT 1
                  FROM public.company_memory_entries_stored AS memory
                 WHERE memory.id = repaired_edge.from_memory_id
                   AND memory.company_id = p_company_id
            ) OR NOT EXISTS (
                SELECT 1
                  FROM public.company_memory_entries_stored AS memory
                 WHERE memory.id = repaired_edge.to_memory_id
                   AND memory.company_id = p_company_id
            ) THEN
                RAISE EXCEPTION
                    'memory edge replay endpoints do not belong to the target company'
                    USING ERRCODE = 'foreign_key_violation';
            END IF;
            SELECT string_agg(
                       format('%1$I = repaired.%1$I', attribute.attname),
                       ', ' ORDER BY attribute.attnum
                   )
              INTO set_clause
              FROM pg_attribute AS attribute
             WHERE attribute.attrelid = 'public.memory_edges'::regclass
               AND attribute.attnum > 0
               AND NOT attribute.attisdropped
               AND attribute.attgenerated = '';
            IF projection_exists THEN
                EXECUTE format(
                    'UPDATE public.memory_edges AS target SET %s '
                    'FROM jsonb_populate_record(NULL::public.memory_edges, $1) '
                    'AS repaired WHERE target.company_id = $2 AND target.id = $3',
                    set_clause
                ) USING replay_snapshot, p_company_id, p_aggregate_id;
            ELSE
                EXECUTE
                    'INSERT INTO public.memory_edges '
                    'SELECT repaired.* '
                    'FROM jsonb_populate_record('
                    'NULL::public.memory_edges, $1) AS repaired'
                    USING replay_snapshot;
            END IF;
        END IF;
    END IF;

    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE,
        'deleted', replay_deleted,
        'aggregate_version', replay_version,
        'source_event_id', source_event_id
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id,
        'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id,
        'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted,
        'result', existing_receipt.result,
        'idempotent', FALSE
    );
END
$$;

-- Preserve the agent-aware wrappers from the preceding migration while adding
-- memory branches at the public function boundary.
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_agent_legacy;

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
    IF p_aggregate_kind IN ('memory_entry', 'memory_edge') THEN
        RETURN QUERY
        SELECT memory.checkpoint_id,
               memory.snapshot,
               memory.aggregate_version,
               memory.deleted,
               memory.source_event_id
          FROM public.company_current_memory_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS memory;
        RETURN;
    END IF;
    RETURN QUERY
    SELECT legacy.checkpoint_id,
           legacy.snapshot,
           legacy.aggregate_version,
           legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_agent_legacy(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_agent_legacy;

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
BEGIN
    IF p_aggregate_kind IN ('memory_entry', 'memory_edge') THEN
        RETURN public.company_record_memory_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_agent_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_agent_legacy;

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
    IF p_aggregate_kind IN ('memory_entry', 'memory_edge') THEN
        RETURN public.company_rebuild_memory_projection(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_agent_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_memory_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_memory_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_agent_legacy(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_memory_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_agent_legacy(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_rebuild_memory_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only, idempotent memory-entry or memory-edge projection rebuild from complete canonical JSON snapshots. It never appends a synthetic memory event.';
COMMENT ON FUNCTION public.company_record_memory_replay_checkpoint(UUID, TEXT, UUID, UUID) IS
    'Admin-only append of a complete memory replay cache at the canonical event head; stale checkpoints are never returned.';
