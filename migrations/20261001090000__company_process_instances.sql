-- Durable process instances for long-running, multi-day company work.
--
-- Until now nothing recorded "this process is at step 4, owned by X, due
-- Friday". Multi-day work only advanced while a live run happened to call a
-- route, and when that run died nothing resumed it. This migration adds:
--
--   company_process_definitions  immutable versioned step lists; a new
--                                version is a new row, never an UPDATE
--   company_process_instances    one row per running process; the automation
--                                tick (src/company_os/process_instances.rs)
--                                creates each step's task, advances on task
--                                completion and raises overdue alerts
--   company_process_instance_events
--                                the canonical append-only history of every
--                                instance, mirroring the per-aggregate idiom
--                                of 20260810171000 (context_policy)
--
-- Aggregate kind: process_instance (event table column process_instance_id).
-- Snapshots hold every instance column except updated_at, with timestamps
-- normalized to UTC text so a snapshot never depends on the session TimeZone.
--
-- Event actor, first non-empty of: hsm.process_instance_event_actor,
-- hsm.event_actor, session_user. Reason / source revision:
-- hsm.process_instance_event_reason / hsm.process_instance_event_source_revision.
-- Causation, correlation and idempotency come from hsm.event_* exactly as in
-- every other ledger.
--
-- Order independence: this migration must apply whether or not the
-- concurrently written 20261001050000 / 20261001080000 migrations exist.
-- Therefore the aggregate-kind CHECK constraints are rebuilt from the kinds
-- the installed constraint already lists plus 'process_instance', instead of
-- being re-declared from a fixed list, the closed-world mappings are edited with the
-- unique-anchor technique of 20261001050000 using the tool_catalog anchors
-- that predate both, and the four generic dispatchers are renamed to the
-- kind-specific suffix _legacy_process_instance (no numbered suffix another
-- migration could also claim) and wrapped, so every prior kind and branch is
-- reached unchanged through the renamed function.

-- ===========================================================================
-- Aggregate-kind CHECK constraints: append 'process_instance' to whatever
-- list is installed. Skipped per table when already present.
-- ===========================================================================

-- pg_get_constraintdef renders the installed list either as
-- ANY (ARRAY['a'::text, ...]) or, once folded, as ANY ('{a,...}'::text[]);
-- both shapes are read back.
DO $do$
DECLARE
    target RECORD;
    definition TEXT;
    literal_body TEXT;
    kinds TEXT[];
BEGIN
    FOR target IN
        SELECT * FROM (VALUES
            ('company_event_schema_registry', 'company_event_schema_registry_kind_chk'),
            ('company_event_stream_anchors', 'company_event_stream_anchors_kind_chk'),
            ('company_aggregate_replay_checkpoints', 'company_aggregate_replay_checkpoints_kind_chk'),
            ('company_projection_repair_receipts', 'company_projection_repair_receipts_kind_chk')
        ) AS constraints(table_name, constraint_name)
    LOOP
        SELECT pg_get_constraintdef(con.oid)
          INTO definition
          FROM pg_constraint AS con
         WHERE con.conrelid = format('public.%I', target.table_name)::regclass
           AND con.conname = target.constraint_name;
        IF definition IS NULL THEN
            RAISE EXCEPTION 'aggregate-kind constraint %.% is missing',
                target.table_name, target.constraint_name;
        END IF;
        literal_body := substring(definition FROM '''\{([a-z0-9_,]*)\}''');
        IF literal_body IS NOT NULL THEN
            kinds := string_to_array(literal_body, ',');
        ELSE
            SELECT array_agg(kind_match[1])
              INTO kinds
              FROM regexp_matches(definition, '''([a-z0-9_]+)''', 'g') AS kind_match;
        END IF;
        IF kinds IS NULL OR cardinality(kinds) < 2 THEN
            RAISE EXCEPTION 'cannot read aggregate kinds from %.%: %',
                target.table_name, target.constraint_name, definition;
        END IF;
        IF 'process_instance' = ANY (kinds) THEN
            CONTINUE;
        END IF;
        SELECT array_agg(DISTINCT kind_name ORDER BY kind_name)
          INTO kinds
          FROM unnest(kinds || 'process_instance'::TEXT) AS kind_name;
        EXECUTE format('ALTER TABLE public.%I DROP CONSTRAINT %I',
            target.table_name, target.constraint_name);
        EXECUTE format(
            'ALTER TABLE public.%I ADD CONSTRAINT %I CHECK (aggregate_kind IN (%s))',
            target.table_name, target.constraint_name,
            (SELECT string_agg(quote_literal(kind_name), ', ' ORDER BY kind_name)
               FROM unnest(kinds) AS kind_name)
        );
    END LOOP;
END
$do$;

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('process_instance', 'process_instance_baseline.v1', 1,
        'company_replay_process_instance', 'baseline', NULL, NULL,
        'migration:20261001090000'),
    ('process_instance', 'process_instance_changed.v1', 1,
        'company_replay_process_instance', 'baseline', NULL, NULL,
        'migration:20261001090000'),
    ('process_instance', 'process_instance_deleted.v1', 1,
        'company_replay_process_instance', 'baseline', NULL, NULL,
        'migration:20261001090000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- ===========================================================================
-- Process definitions: immutable, versioned.
-- ===========================================================================

-- Each step: {key, title, task_title, task_specification, owner,
-- due_after_hours, requires_human}, and nothing else. owner is an agent name
-- or 'dri:<domain>'. Keys are at most 48 characters so the task-type key
-- 'process.<definition>.<step>' stays inside the 128-character tasks limit.
CREATE OR REPLACE FUNCTION public.company_process_definition_steps_are_valid(
    p_steps JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    step JSONB;
    seen TEXT[] := ARRAY[]::TEXT[];
    hours NUMERIC;
BEGIN
    IF p_steps IS NULL
       OR jsonb_typeof(p_steps) <> 'array'
       OR jsonb_array_length(p_steps) < 1
       OR jsonb_array_length(p_steps) > 50 THEN
        RETURN FALSE;
    END IF;
    FOR step IN SELECT element FROM jsonb_array_elements(p_steps) AS element LOOP
        IF jsonb_typeof(step) <> 'object'
           OR NOT step ?& ARRAY[
               'key', 'title', 'task_title', 'task_specification', 'owner',
               'due_after_hours', 'requires_human'
           ]
           OR (SELECT count(*) FROM jsonb_object_keys(step)) <> 7
           OR jsonb_typeof(step -> 'key') <> 'string'
           OR jsonb_typeof(step -> 'title') <> 'string'
           OR jsonb_typeof(step -> 'task_title') <> 'string'
           OR jsonb_typeof(step -> 'task_specification') <> 'string'
           OR jsonb_typeof(step -> 'owner') <> 'string'
           OR jsonb_typeof(step -> 'due_after_hours') <> 'number'
           OR jsonb_typeof(step -> 'requires_human') <> 'boolean' THEN
            RETURN FALSE;
        END IF;
        IF (step ->> 'key') !~ '^[a-z0-9][a-z0-9_-]{0,47}$'
           OR (step ->> 'key') = ANY(seen) THEN
            RETURN FALSE;
        END IF;
        seen := seen || (step ->> 'key');
        IF btrim(step ->> 'title') = '' OR char_length(step ->> 'title') > 200
           OR btrim(step ->> 'task_title') = '' OR char_length(step ->> 'task_title') > 300
           OR char_length(step ->> 'task_specification') > 20000
           OR btrim(step ->> 'owner') = '' OR char_length(step ->> 'owner') > 128
           OR (step ->> 'owner') <> btrim(step ->> 'owner')
           OR ((step ->> 'owner') LIKE 'dri:%'
               AND (step ->> 'owner') !~ '^dri:[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$') THEN
            RETURN FALSE;
        END IF;
        hours := (step ->> 'due_after_hours')::NUMERIC;
        IF hours <> trunc(hours) OR hours < 1 OR hours > 8760 THEN
            RETURN FALSE;
        END IF;
    END LOOP;
    RETURN TRUE;
END
$$;

CREATE TABLE public.company_process_definitions (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    title       TEXT NOT NULL,
    version     INTEGER NOT NULL,
    steps       JSONB NOT NULL,
    created_by  TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_process_definitions_key_chk
        CHECK (key ~ '^[a-z0-9][a-z0-9_-]{0,47}$'),
    CONSTRAINT company_process_definitions_title_chk
        CHECK (btrim(title) <> '' AND char_length(title) <= 200),
    CONSTRAINT company_process_definitions_version_chk CHECK (version > 0),
    CONSTRAINT company_process_definitions_steps_chk
        CHECK (public.company_process_definition_steps_are_valid(steps)),
    CONSTRAINT company_process_definitions_created_by_chk
        CHECK (btrim(created_by) <> '' AND char_length(created_by) <= 256),
    CONSTRAINT company_process_definitions_version_uq UNIQUE (company_id, key, version),
    CONSTRAINT company_process_definitions_company_id_id_uq UNIQUE (company_id, id)
);

COMMENT ON TABLE public.company_process_definitions IS
    'Immutable versioned process step lists; a new version is a new row.';

CREATE OR REPLACE FUNCTION public.company_process_definitions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company erasure cascades through here; trigger depth is the reliable
    -- signal for an FK-driven delete (the 20260730090000 idiom).
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_process_definitions is immutable; % is forbidden (create a new version)', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_process_definitions_immutable
    BEFORE UPDATE OR DELETE ON public.company_process_definitions
    FOR EACH ROW EXECUTE FUNCTION public.company_process_definitions_forbid_mutation();

-- ===========================================================================
-- Process instances (the projection) and their snapshot contract.
-- ===========================================================================

CREATE TABLE public.company_process_instances (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    definition_id         UUID NOT NULL,
    subject_ref           TEXT NOT NULL,
    owner                 TEXT NOT NULL,
    state                 TEXT NOT NULL DEFAULT 'running',
    current_step          INTEGER NOT NULL DEFAULT 1,
    current_task_id       UUID,
    next_due_at           TIMESTAMPTZ,
    overdue_alerted_step  INTEGER,
    status_reason         TEXT,
    started_by            TEXT NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    completed_at          TIMESTAMPTZ,
    CONSTRAINT company_process_instances_definition_fk
        FOREIGN KEY (company_id, definition_id)
        REFERENCES public.company_process_definitions(company_id, id),
    CONSTRAINT company_process_instances_state_chk
        CHECK (state IN ('running', 'waiting', 'completed', 'cancelled', 'failed')),
    CONSTRAINT company_process_instances_step_chk CHECK (current_step >= 1),
    CONSTRAINT company_process_instances_alerted_step_chk
        CHECK (overdue_alerted_step IS NULL OR overdue_alerted_step >= 1),
    CONSTRAINT company_process_instances_subject_chk
        CHECK (btrim(subject_ref) <> '' AND char_length(subject_ref) <= 512),
    CONSTRAINT company_process_instances_owner_chk
        CHECK (btrim(owner) <> '' AND char_length(owner) <= 256),
    CONSTRAINT company_process_instances_started_by_chk
        CHECK (btrim(started_by) <> '' AND char_length(started_by) <= 256),
    CONSTRAINT company_process_instances_reason_chk
        CHECK (status_reason IS NULL OR char_length(status_reason) <= 1024),
    CONSTRAINT company_process_instances_terminal_chk CHECK (
        (state IN ('completed', 'cancelled', 'failed')) = (completed_at IS NOT NULL)
        AND (state IN ('running', 'waiting') OR next_due_at IS NULL)
    )
);

-- One live instance per definition version and subject; the start route also
-- refuses a second live instance across versions of the same key.
CREATE UNIQUE INDEX company_process_instances_live_subject_uq
    ON public.company_process_instances(company_id, definition_id, subject_ref)
    WHERE state IN ('running', 'waiting');
CREATE INDEX company_process_instances_live_idx
    ON public.company_process_instances(company_id, updated_at, id)
    WHERE state IN ('running', 'waiting');
CREATE INDEX company_process_instances_list_idx
    ON public.company_process_instances(company_id, created_at DESC, id);
CREATE INDEX company_process_instances_task_idx
    ON public.company_process_instances(company_id, current_task_id)
    WHERE current_task_id IS NOT NULL;

COMMENT ON TABLE public.company_process_instances IS
    'Replayable projection of company_process_instance_events: where a long-running process is, who owns it and when its step is due.';

CREATE OR REPLACE FUNCTION public.company_process_instance_snapshot_utc(
    p_value JSONB
) RETURNS JSONB
LANGUAGE sql
STABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_value IS NULL OR jsonb_typeof(p_value) = 'null' THEN 'null'::JSONB
        ELSE to_jsonb(to_char(
            (p_value #>> '{}')::TIMESTAMPTZ AT TIME ZONE 'UTC',
            'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'
        ))
    END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
STABLE
STRICT
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'definition_id', p_snapshot -> 'definition_id',
        'subject_ref', p_snapshot -> 'subject_ref',
        'owner', p_snapshot -> 'owner',
        'state', p_snapshot -> 'state',
        'current_step', p_snapshot -> 'current_step',
        'current_task_id', COALESCE(p_snapshot -> 'current_task_id', 'null'::JSONB),
        'next_due_at', public.company_process_instance_snapshot_utc(p_snapshot -> 'next_due_at'),
        'overdue_alerted_step', COALESCE(p_snapshot -> 'overdue_alerted_step', 'null'::JSONB),
        'status_reason', COALESCE(p_snapshot -> 'status_reason', 'null'::JSONB),
        'started_by', p_snapshot -> 'started_by',
        'created_at', public.company_process_instance_snapshot_utc(p_snapshot -> 'created_at'),
        'completed_at', public.company_process_instance_snapshot_utc(p_snapshot -> 'completed_at')
    )
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY[
           'id', 'company_id', 'definition_id', 'subject_ref', 'owner', 'state',
           'current_step', 'current_task_id', 'next_due_at',
           'overdue_alerted_step', 'status_reason', 'started_by', 'created_at',
           'completed_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'definition_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'subject_ref') = 'string'
       AND jsonb_typeof(p_snapshot -> 'owner') = 'string'
       AND jsonb_typeof(p_snapshot -> 'state') = 'string'
       AND (p_snapshot ->> 'state') IN ('running', 'waiting', 'completed', 'cancelled', 'failed')
       AND jsonb_typeof(p_snapshot -> 'current_step') = 'number'
       AND jsonb_typeof(p_snapshot -> 'current_task_id') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'next_due_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'overdue_alerted_step') IN ('number', 'null')
       AND jsonb_typeof(p_snapshot -> 'status_reason') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'started_by') = 'string'
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'completed_at') IN ('string', 'null')
$$;

-- ===========================================================================
-- Canonical event stream.
-- ===========================================================================

CREATE TABLE public.company_process_instance_events (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    process_instance_id  UUID NOT NULL,
    aggregate_version    BIGINT NOT NULL,
    event_type           TEXT NOT NULL,
    schema_version       SMALLINT NOT NULL DEFAULT 1,
    from_snapshot        JSONB,
    snapshot             JSONB,
    actor                TEXT NOT NULL,
    reason               TEXT,
    source_revision      TEXT,
    causation_id         UUID,
    correlation_id       UUID,
    idempotency_key      TEXT,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_process_instance_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_process_instance_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_process_instance_events_kind_chk CHECK (event_type IN (
        'process_instance_baseline.v1', 'process_instance_changed.v1',
        'process_instance_deleted.v1'
    )),
    CONSTRAINT company_process_instance_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_process_instance_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_process_instance_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_process_instance_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_process_instance_events_shape_chk CHECK (
        (event_type = 'process_instance_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'process_instance_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'process_instance_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_process_instance_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_process_instance_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_process_instance_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_process_instance_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, process_instance_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, process_instance_id, 'id'
        )
    ),
    CONSTRAINT company_process_instance_events_version_uq
        UNIQUE (company_id, process_instance_id, aggregate_version)
);

CREATE INDEX company_process_instance_events_replay_idx
    ON public.company_process_instance_events(
        company_id, process_instance_id, aggregate_version
    );
CREATE UNIQUE INDEX company_process_instance_events_idempotency_uq
    ON public.company_process_instance_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_process_instance_events IS
    'Canonical immutable process-instance snapshots; company_process_instances is a replay cache.';

CREATE OR REPLACE FUNCTION public.company_process_instance_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
BEGIN
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN
        NEW.causation_id := raw_causation::UUID;
    END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN
        NEW.correlation_id := raw_correlation::UUID;
    END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN
        NEW.idempotency_key := raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN
        NEW.idempotency_key := btrim(NEW.idempotency_key);
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = 'process_instance'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported process-instance event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- Append-only; the company-erasure cascade is exempt by trigger depth (the
-- 20260730090000 idiom) and a direct DELETE stays refused.
CREATE OR REPLACE FUNCTION public.company_process_instance_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_process_instance_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_append_baseline(
    p_company_id UUID, p_process_instance_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('process_instance') THEN
        RETURN;
    END IF;
    normalized := public.company_process_instance_snapshot_normalize(p_snapshot);
    IF NOT public.company_process_instance_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_process_instance_id, 'id'
       ) THEN
        RAISE EXCEPTION 'process-instance baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_process_instance_events(
        company_id, process_instance_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_process_instance_id, 1, 'process_instance_baseline.v1', 1,
        NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.process_instance_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.process_instance_event_reason', true), ''),
        NULLIF(current_setting('hsm.process_instance_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_append_transition(
    p_company_id UUID,
    p_process_instance_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('process_instance') THEN
        RETURN;
    END IF;
    normalized_from := public.company_process_instance_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_process_instance_snapshot_normalize(p_to_snapshot);
    IF p_to_snapshot IS NOT NULL
       AND normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_process_instance_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_process_instance_id, 'id'
       )
       OR (
           p_to_snapshot IS NOT NULL
           AND (
               NOT public.company_process_instance_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_process_instance_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'process-instance transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id
       AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'process-instance history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'process_instance_deleted.v1' THEN
        RAISE EXCEPTION 'deleted process-instance history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'process-instance projection drift at event version %',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_process_instance_events(
        company_id, process_instance_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_process_instance_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'process_instance_deleted.v1'
             ELSE 'process_instance_changed.v1' END,
        1, normalized_from,
        CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            NULLIF(current_setting('hsm.process_instance_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.process_instance_event_reason', true), ''),
        NULLIF(current_setting('hsm.process_instance_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_after_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_process_instance_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('process_instance') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.definition_id IS DISTINCT FROM OLD.definition_id
       OR NEW.subject_ref IS DISTINCT FROM OLD.subject_ref
       OR NEW.started_by IS DISTINCT FROM OLD.started_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'process-instance aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF OLD.state IN ('completed', 'cancelled', 'failed')
       AND NEW.state IS DISTINCT FROM OLD.state THEN
        RAISE EXCEPTION 'process instance % is %, a terminal state', OLD.id, OLD.state
            USING ERRCODE = 'check_violation';
    END IF;
    NEW.updated_at := clock_timestamp();
    PERFORM public.company_process_instance_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_before_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('process_instance') THEN
        RETURN OLD;
    END IF;
    -- Company erasure removes the whole stream; do not append a tombstone.
    IF pg_trigger_depth() > 1 OR NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_process_instance_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE TRIGGER company_process_instance_events_provenance_before_insert
    BEFORE INSERT ON public.company_process_instance_events
    FOR EACH ROW EXECUTE FUNCTION public.company_process_instance_event_provenance_before_insert();
CREATE TRIGGER company_process_instance_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_process_instance_events
    FOR EACH ROW EXECUTE FUNCTION public.company_process_instance_events_forbid_mutation();
CREATE TRIGGER company_process_instances_after_insert
    AFTER INSERT ON public.company_process_instances
    FOR EACH ROW EXECUTE FUNCTION public.company_process_instance_after_insert();
CREATE TRIGGER company_process_instances_before_update
    BEFORE UPDATE ON public.company_process_instances
    FOR EACH ROW EXECUTE FUNCTION public.company_process_instance_before_update();
CREATE TRIGGER company_process_instances_before_delete
    BEFORE DELETE ON public.company_process_instances
    FOR EACH ROW EXECUTE FUNCTION public.company_process_instance_before_delete();

-- Cross-ledger command envelopes bind this ledger like every other one.
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_process_instance_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();

-- Tenant isolation. ENABLE (not FORCE), like the other event-sourced
-- projections: runtime connections are bound by the policy and the runtime
-- module always opens tenant transactions, while the SECURITY DEFINER replay
-- and repair functions keep working for the owner.
ALTER TABLE public.company_process_definitions ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_process_definitions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
ALTER TABLE public.company_process_instances ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_process_instances
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
ALTER TABLE public.company_process_instance_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_process_instance_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE ALL ON public.company_process_definitions FROM PUBLIC;
REVOKE ALL ON public.company_process_instances FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_process_instance_events FROM PUBLIC;

-- ===========================================================================
-- Replay, drift, checkpoints, repair, schema registration.
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_replay_process_instance(
    p_company_id UUID, p_process_instance_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type,
               event.from_snapshot, event.snapshot
          FROM public.company_process_instance_events AS event
         WHERE event.company_id = p_company_id
           AND event.process_instance_id = p_process_instance_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_process_instance_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'process-instance predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_process_instance_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'process-instance snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_process_instance_id, 'id',
            'process-instance predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_process_instance_id, 'id',
            'process-instance'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'process-instance event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'process_instance_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'process-instance version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'process-instance history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'process-instance predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'process_instance_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'process_instance_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported process-instance event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'process-instance history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_process_instance_projection_drift(
    p_company_id UUID, p_process_instance_id UUID
) RETURNS TABLE(
    company_id UUID, process_instance_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_row
      FROM public.company_replay_process_instance(p_company_id, p_process_instance_id) AS replay;
    SELECT public.company_process_instance_snapshot_normalize(to_jsonb(instance))
      INTO projected_snapshot
      FROM public.company_process_instances AS instance
     WHERE instance.company_id = p_company_id AND instance.id = p_process_instance_id;
    company_id := p_company_id;
    process_instance_id := p_process_instance_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted
             AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_process_instance_replay_checkpoint(
    p_company_id UUID, p_process_instance_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'process_instance'
       AND candidate.aggregate_id = p_process_instance_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id
       AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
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

CREATE OR REPLACE FUNCTION public.company_record_process_instance_replay_checkpoint(
    p_company_id UUID, p_process_instance_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID; locked_row RECORD;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording process-instance replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'process-instance checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('process_instance:' || p_process_instance_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_process_instances AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_process_instance_id
     FOR UPDATE;
    SELECT 1 INTO locked_row FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'process_instance'
       AND checkpoint.aggregate_id = p_process_instance_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_process_instance(p_company_id, p_process_instance_id) AS replay;
    SELECT event.id INTO source_event_id FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint process-instance without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'process_instance', p_process_instance_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'process_instance'
       AND checkpoint.aggregate_id = p_process_instance_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION 'process-instance checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_process_instance_projection(
    p_company_id UUID, p_process_instance_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    repaired public.company_process_instances%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'process-instance projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'process-instance projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('process_instance:' || p_process_instance_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_process_instances AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_process_instance_id
     FOR UPDATE;
    SELECT 1 INTO locked_row FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'process_instance'
       AND receipt.aggregate_id = p_process_instance_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_process_instance(p_company_id, p_process_instance_id) AS replay;
    SELECT EXISTS (SELECT 1 FROM public.company_process_instances AS projection
                    WHERE projection.company_id = p_company_id
                      AND projection.id = p_process_instance_id)
      INTO projection_exists;
    SELECT event.id INTO source_event_id FROM public.company_process_instance_events AS event
     WHERE event.company_id = p_company_id AND event.process_instance_id = p_process_instance_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair process-instance without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'process_instance', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_process_instances
         WHERE company_id = p_company_id AND id = p_process_instance_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.company_process_instances, replay_row.snapshot);
        IF repaired.id IS DISTINCT FROM p_process_instance_id
           OR repaired.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'process-instance replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        -- updated_at is not part of the snapshot.
        repaired.updated_at := clock_timestamp();
        IF projection_exists THEN
            IF EXISTS (
                SELECT 1 FROM public.company_process_instances AS target
                 WHERE target.company_id = p_company_id
                   AND target.id = p_process_instance_id
                   AND (target.definition_id IS DISTINCT FROM repaired.definition_id
                        OR target.subject_ref IS DISTINCT FROM repaired.subject_ref)
            ) THEN
                RAISE EXCEPTION 'process-instance natural identity mismatch during repair'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.company_process_instances AS target
               SET owner = repaired.owner,
                   state = repaired.state,
                   current_step = repaired.current_step,
                   current_task_id = repaired.current_task_id,
                   next_due_at = repaired.next_due_at,
                   overdue_alerted_step = repaired.overdue_alerted_step,
                   status_reason = repaired.status_reason,
                   started_by = repaired.started_by,
                   created_at = repaired.created_at,
                   updated_at = repaired.updated_at,
                   completed_at = repaired.completed_at
             WHERE target.company_id = p_company_id AND target.id = p_process_instance_id;
        ELSE
            INSERT INTO public.company_process_instances VALUES (repaired.*);
        END IF;
    END IF;
    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE,
        'deleted', replay_row.deleted,
        'aggregate_version', replay_row.aggregate_version,
        'source_event_id', source_event_id
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, 'process_instance', p_process_instance_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'process_instance'
       AND receipt.aggregate_id = p_process_instance_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_process_instance_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; normalized_event_type TEXT := btrim(p_event_type);
    normalized_decoder TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind IS DISTINCT FROM 'process_instance' THEN
        RAISE EXCEPTION 'unsupported process-instance schema aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = ''
       OR COALESCE(normalized_decoder, '') = ''
       OR COALESCE(normalized_migration, '') = ''
       OR normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'process-instance schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = 'process_instance'
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'process-instance schema identity is already bound to different evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'aggregate_kind', existing.aggregate_kind, 'event_type', existing.event_type,
            'schema_version', existing.schema_version, 'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref, 'migration_ref', existing.migration_ref,
            'idempotent', TRUE
        );
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline'
           OR p_predecessor_schema_version IS NOT NULL
           OR normalized_upcaster IS NOT NULL THEN
            RAISE EXCEPTION 'process-instance schema version 1 must be a baseline'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version <= 0
           OR p_predecessor_schema_version >= p_schema_version
           OR (normalized_mode = 'upcast' AND normalized_upcaster IS NULL)
           OR (normalized_mode <> 'upcast' AND normalized_upcaster IS NOT NULL)
           OR NOT EXISTS (
               SELECT 1 FROM public.company_event_schema_registry AS predecessor
                WHERE predecessor.aggregate_kind = 'process_instance'
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'process-instance schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        'process_instance', normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', 'process_instance', 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

-- ===========================================================================
-- Additive edits to closed-world mappings (the 20261001050000 technique).
-- Each insertion goes before the tool_catalog entry, which predates both
-- concurrent migrations; the edit refuses to run if the anchor is not unique
-- and is skipped when already applied.
-- ===========================================================================

DO $do$
DECLARE
    edit RECORD;
    definition TEXT;
    occurrences INTEGER;
BEGIN
    FOR edit IN
        SELECT * FROM (VALUES
            (
                'public.company_replay_registry_assert_event(text,text,integer)',
                'company_replay_process_instance',
                $marker$('tool_catalog', 'company_replay_tool_catalog'),$marker$,
                $insertion$('process_instance', 'company_replay_process_instance'),
              $insertion$
            ),
            (
                'public.company_replay_registry_assert_history(text,uuid,uuid)',
                'company_process_instance_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'process_instance' THEN
                event_table := 'company_process_instance_events';
                aggregate_column := 'process_instance_id';
            $insertion$
            ),
            (
                -- The public exporter asserts the signed tenant and reaches
                -- this closed mapping through the v17 compatibility chain.
                'public.company_export_event_stream_head_unbound_v17(uuid,text,uuid)',
                'company_process_instance_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'process_instance' THEN
            event_table := 'company_process_instance_events';
            aggregate_column := 'process_instance_id';
        $insertion$
            ),
            (
                'public.company_event_command_aggregate_kind(text)',
                'company_process_instance_events',
                $marker$WHEN 'company_tool_catalog_events' THEN 'tool_catalog'$marker$,
                $insertion$WHEN 'company_process_instance_events' THEN 'process_instance'
        $insertion$
            )
        ) AS edits(target, applied_marker, anchor, insertion)
    LOOP
        definition := pg_get_functiondef(edit.target::regprocedure);
        IF strpos(definition, edit.applied_marker) > 0 THEN
            CONTINUE;
        END IF;
        occurrences := (length(definition) - length(replace(definition, edit.anchor, '')))
            / length(edit.anchor);
        IF occurrences <> 1 THEN
            RAISE EXCEPTION 'cannot locate a unique insertion point in % (% matches)',
                edit.target, occurrences;
        END IF;
        EXECUTE replace(definition, edit.anchor, edit.insertion || edit.anchor);
    END LOOP;
END
$do$;

-- ===========================================================================
-- Generic dispatchers: rename the installed wrapper to a kind-specific name
-- and route process_instance first. Every other kind falls through to the
-- renamed function unchanged, whichever migration installed it.
-- ===========================================================================

ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_process_instance;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_process_instance;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_process_instance;
ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy_process_instance;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'process_instance' THEN
        RETURN QUERY SELECT typed.checkpoint_id, typed.snapshot,
               typed.aggregate_version, typed.deleted, typed.source_event_id
          FROM public.company_current_process_instance_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS typed;
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_process_instance(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'process_instance' THEN
        RETURN public.company_record_process_instance_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_process_instance(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'process_instance' THEN
        RETURN public.company_rebuild_process_instance_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_process_instance(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'process_instance' THEN
        RETURN public.company_register_process_instance_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_process_instance(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

-- ===========================================================================
-- Company journal: the event ledger joins the hash chain when the journal
-- (20261001060000) is installed.
-- ===========================================================================

DO $$
BEGIN
    IF to_regclass('public.company_journal_tables') IS NOT NULL THEN
        INSERT INTO public.company_journal_tables(table_name, added_by_migration)
        VALUES ('company_process_instance_events', '20261001090000')
        ON CONFLICT (table_name) DO NOTHING;
        EXECUTE 'CREATE TRIGGER company_journal_enqueue AFTER INSERT ON public.company_process_instance_events '
                'FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue()';
    END IF;
END
$$;

-- ===========================================================================
-- Privileges. Every new function starts private; role DDL is conditional.
-- ===========================================================================

REVOKE ALL ON FUNCTION public.company_process_definition_steps_are_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_definitions_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_snapshot_utc(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_process_instance(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_process_instance_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_process_instance_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_process_instance_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_process_instance_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_process_instance_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
DECLARE
    role_name TEXT;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_process_instance_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_process_instance_projection(UUID, UUID, UUID),
            public.company_register_process_instance_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_process_definitions TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_process_instances TO hsm_company_runtime;
    END IF;
    FOREACH role_name IN ARRAY ARRAY['hsm_company_readonly', 'hsm_company_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT SELECT ON public.company_process_definitions, '
                'public.company_process_instances, '
                'public.company_process_instance_events TO %I',
                role_name
            );
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION '
                'public.company_process_definition_steps_are_valid(JSONB), '
                'public.company_process_instance_snapshot_utc(JSONB), '
                'public.company_process_instance_snapshot_normalize(JSONB), '
                'public.company_process_instance_snapshot_is_valid(JSONB), '
                'public.company_replay_process_instance(UUID, UUID), '
                'public.company_process_instance_projection_drift(UUID, UUID), '
                'public.company_current_process_instance_replay_checkpoint(UUID, UUID), '
                'public.company_current_replay_checkpoint(UUID, TEXT, UUID) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

COMMENT ON FUNCTION public.company_replay_process_instance(UUID, UUID) IS
    'Deterministic replay of a complete process-instance event stream.';
COMMENT ON FUNCTION public.company_rebuild_process_instance_projection(UUID, UUID, UUID) IS
    'Admin-only process-instance projection repair from canonical immutable history.';
