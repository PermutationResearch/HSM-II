-- Immutable lifecycle history for scheduler and runtime-liveness projections.
--
-- `automation_jobs`, `runtime_daemons`, and `company_trigger_subscriptions`
-- remain operational projections. Every complete row mutation is appended to a
-- typed immutable stream. Current state is obtained by replaying that stream;
-- the shared checkpoint table is only a cache of a replay result and may be
-- used when its source event is still the stream head.

-- ── Extend the closed-world aggregate registries ────────────────────────────

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription'
        ));

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution',
            'automation_job', 'runtime_daemon', 'trigger_subscription'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution',
            'automation_job', 'runtime_daemon', 'trigger_subscription'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('automation_job', 'automation_job_baseline.v1', 1,
        'company_replay_automation_job', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('automation_job', 'automation_job_changed.v1', 1,
        'company_replay_automation_job', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('automation_job', 'automation_job_deleted.v1', 1,
        'company_replay_automation_job', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('runtime_daemon', 'runtime_daemon_baseline.v1', 1,
        'company_replay_runtime_daemon', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('runtime_daemon', 'runtime_daemon_changed.v1', 1,
        'company_replay_runtime_daemon', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('runtime_daemon', 'runtime_daemon_deleted.v1', 1,
        'company_replay_runtime_daemon', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('trigger_subscription', 'trigger_subscription_baseline.v1', 1,
        'company_replay_trigger_subscription', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('trigger_subscription', 'trigger_subscription_changed.v1', 1,
        'company_replay_trigger_subscription', 'baseline', NULL, NULL,
        'migration:20260809181000'),
    ('trigger_subscription', 'trigger_subscription_deleted.v1', 1,
        'company_replay_trigger_subscription', 'baseline', NULL, NULL,
        'migration:20260809181000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- ── Typed immutable event tables ────────────────────────────────────────────

CREATE TABLE public.company_automation_job_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    job_id            UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_automation_job_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_automation_job_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_automation_job_events_kind_chk
        CHECK (event_type IN (
            'automation_job_baseline.v1', 'automation_job_changed.v1',
            'automation_job_deleted.v1'
        )),
    CONSTRAINT company_automation_job_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_automation_job_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_automation_job_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_automation_job_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_automation_job_events_shape_chk
        CHECK (
            (event_type = 'automation_job_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'automation_job_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'automation_job_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_automation_job_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'id', 'company_id', 'kind', 'status', 'payload', 'attempts',
                    'max_attempts', 'next_run_at', 'last_error',
                    'idempotency_key', 'created_at', 'updated_at'
                ]
            ))
            AND
            (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'id', 'company_id', 'kind', 'status', 'payload', 'attempts',
                    'max_attempts', 'next_run_at', 'last_error',
                    'idempotency_key', 'created_at', 'updated_at'
                ]
            ))
        ),
    CONSTRAINT company_automation_job_events_version_uq
        UNIQUE (company_id, job_id, aggregate_version)
);

CREATE TABLE public.company_runtime_daemon_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    daemon_id         UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_runtime_daemon_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_runtime_daemon_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_runtime_daemon_events_kind_chk
        CHECK (event_type IN (
            'runtime_daemon_baseline.v1', 'runtime_daemon_changed.v1',
            'runtime_daemon_deleted.v1'
        )),
    CONSTRAINT company_runtime_daemon_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_runtime_daemon_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_runtime_daemon_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_runtime_daemon_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_runtime_daemon_events_shape_chk
        CHECK (
            (event_type = 'runtime_daemon_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'runtime_daemon_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'runtime_daemon_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_runtime_daemon_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'id', 'company_id', 'device_id', 'agent_ref', 'host',
                    'platform', 'detected_clis', 'poll_interval_secs', 'status',
                    'daemon_version', 'metadata', 'execution_backend',
                    'execution_endpoint', 'registered_at', 'last_heartbeat_at'
                ]
            ))
            AND
            (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'id', 'company_id', 'device_id', 'agent_ref', 'host',
                    'platform', 'detected_clis', 'poll_interval_secs', 'status',
                    'daemon_version', 'metadata', 'execution_backend',
                    'execution_endpoint', 'registered_at', 'last_heartbeat_at'
                ]
            ))
        ),
    CONSTRAINT company_runtime_daemon_events_version_uq
        UNIQUE (company_id, daemon_id, aggregate_version)
);

CREATE TABLE public.company_trigger_subscription_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    subscription_id   UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_trigger_subscription_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_trigger_subscription_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_trigger_subscription_events_kind_chk
        CHECK (event_type IN (
            'trigger_subscription_baseline.v1',
            'trigger_subscription_changed.v1',
            'trigger_subscription_deleted.v1'
        )),
    CONSTRAINT company_trigger_subscription_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_trigger_subscription_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_trigger_subscription_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_trigger_subscription_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_trigger_subscription_events_shape_chk
        CHECK (
            (event_type = 'trigger_subscription_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'trigger_subscription_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'trigger_subscription_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_trigger_subscription_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'id', 'company_id', 'connector_key', 'provider_key',
                    'account_ref', 'event_type', 'trigger_kind', 'filter_spec',
                    'action_type', 'action_payload', 'target_session_key',
                    'status', 'last_delivered_at', 'last_error', 'created_by',
                    'created_at', 'updated_at', 'last_fired_at'
                ]
            ))
            AND
            (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'id', 'company_id', 'connector_key', 'provider_key',
                    'account_ref', 'event_type', 'trigger_kind', 'filter_spec',
                    'action_type', 'action_payload', 'target_session_key',
                    'status', 'last_delivered_at', 'last_error', 'created_by',
                    'created_at', 'updated_at', 'last_fired_at'
                ]
            ))
        ),
    CONSTRAINT company_trigger_subscription_events_version_uq
        UNIQUE (company_id, subscription_id, aggregate_version)
);

CREATE INDEX company_automation_job_events_replay_idx
    ON public.company_automation_job_events(company_id, job_id, aggregate_version);
CREATE INDEX company_runtime_daemon_events_replay_idx
    ON public.company_runtime_daemon_events(company_id, daemon_id, aggregate_version);
CREATE INDEX company_trigger_subscription_events_replay_idx
    ON public.company_trigger_subscription_events(
        company_id, subscription_id, aggregate_version
    );

CREATE UNIQUE INDEX company_automation_job_events_idempotency_uq
    ON public.company_automation_job_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE UNIQUE INDEX company_runtime_daemon_events_idempotency_uq
    ON public.company_runtime_daemon_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE UNIQUE INDEX company_trigger_subscription_events_idempotency_uq
    ON public.company_trigger_subscription_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_automation_job_events IS
    'Canonical immutable complete automation_jobs row snapshots; the job row is a replayable scheduler cache.';
COMMENT ON TABLE public.company_runtime_daemon_events IS
    'Canonical immutable complete runtime_daemons row snapshots; the daemon row is a replayable liveness cache.';
COMMENT ON TABLE public.company_trigger_subscription_events IS
    'Canonical immutable complete company_trigger_subscriptions row snapshots; the subscription row is a replayable delivery cache.';

-- Existing rows receive one truthful baseline at the migration boundary. The
-- projection triggers are installed only after these inserts so no baseline is
-- doubled.
INSERT INTO public.company_automation_job_events(
    company_id, job_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT job.company_id, job.id, 1, 'automation_job_baseline.v1', 1,
       NULL, to_jsonb(job), 'migration:20260809181000',
       'migration boundary baseline', '20260809181000'
  FROM public.automation_jobs AS job
 ORDER BY job.company_id, job.id;

INSERT INTO public.company_runtime_daemon_events(
    company_id, daemon_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT daemon.company_id, daemon.id, 1, 'runtime_daemon_baseline.v1', 1,
       NULL, to_jsonb(daemon), 'migration:20260809181000',
       'migration boundary baseline', '20260809181000'
  FROM public.runtime_daemons AS daemon
 ORDER BY daemon.company_id, daemon.id;

INSERT INTO public.company_trigger_subscription_events(
    company_id, subscription_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT subscription.company_id, subscription.id, 1,
       'trigger_subscription_baseline.v1', 1,
       NULL, to_jsonb(subscription), 'migration:20260809181000',
       'migration boundary baseline', '20260809181000'
  FROM public.company_trigger_subscriptions AS subscription
 ORDER BY subscription.company_id, subscription.id;

-- ── Shared scheduler event append/replay primitives ────────────────────────

CREATE OR REPLACE FUNCTION public.company_scheduler_event_provenance_before_insert()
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
    v_aggregate_kind TEXT;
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

    v_aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_automation_job_events' THEN 'automation_job'
        WHEN 'company_runtime_daemon_events' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscription_events' THEN 'trigger_subscription'
        ELSE NULL
    END;
    IF v_aggregate_kind IS NULL
       OR NOT EXISTS (
           SELECT 1
             FROM public.company_event_schema_registry AS schema
            WHERE schema.aggregate_kind = v_aggregate_kind
              AND schema.event_type = NEW.event_type
              AND schema.schema_version = NEW.schema_version
       ) THEN
        RAISE EXCEPTION
            'unsupported immutable scheduler event schema: table %, type %, version %',
            TG_TABLE_NAME, NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_event_mapping(
    p_aggregate_kind TEXT,
    OUT event_table TEXT,
    OUT aggregate_column TEXT,
    OUT event_prefix TEXT
) RETURNS RECORD
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    CASE p_aggregate_kind
        WHEN 'automation_job' THEN
            event_table := 'company_automation_job_events';
            aggregate_column := 'job_id';
            event_prefix := 'automation_job';
        WHEN 'runtime_daemon' THEN
            event_table := 'company_runtime_daemon_events';
            aggregate_column := 'daemon_id';
            event_prefix := 'runtime_daemon';
        WHEN 'trigger_subscription' THEN
            event_table := 'company_trigger_subscription_events';
            aggregate_column := 'subscription_id';
            event_prefix := 'trigger_subscription';
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_append_baseline(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    EXECUTE format(
        'INSERT INTO public.%I(
             company_id, %I, aggregate_version, event_type, schema_version,
             from_snapshot, snapshot, actor, reason, source_revision
         ) VALUES ($1,$2,1,$3,1,NULL,$4,
             COALESCE(NULLIF(current_setting($5,true),''''),session_user),
             NULLIF(current_setting($6,true),''''),
             NULLIF(current_setting($7,true),''''))',
        mapping.event_table, mapping.aggregate_column
    ) USING
        p_company_id,
        p_aggregate_id,
        mapping.event_prefix || '_baseline.v1',
        p_snapshot,
        'hsm.' || p_aggregate_kind || '_event_actor',
        'hsm.' || p_aggregate_kind || '_event_reason',
        'hsm.' || p_aggregate_kind || '_event_source_revision';
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_append_transition(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    previous_event RECORD;
    next_event_type TEXT;
    actor TEXT;
    reason TEXT;
    source_revision TEXT;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION '% transition is missing its predecessor', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    EXECUTE format(
        'SELECT event.aggregate_version, event.event_type, event.snapshot
           FROM public.%I AS event
          WHERE event.company_id = $1
            AND event.%I = $2
          ORDER BY event.aggregate_version DESC
          LIMIT 1
          FOR UPDATE',
        mapping.event_table, mapping.aggregate_column
    ) INTO previous_event USING p_company_id, p_aggregate_id;

    IF NOT FOUND THEN
        RAISE EXCEPTION '% history has no baseline', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = mapping.event_prefix || '_deleted.v1' THEN
        RAISE EXCEPTION 'deleted % history cannot be extended', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            '% projection drift: event version % does not match the projection',
            p_aggregate_kind, previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    next_event_type := CASE
        WHEN p_to_snapshot IS NULL THEN mapping.event_prefix || '_deleted.v1'
        ELSE mapping.event_prefix || '_changed.v1'
    END;
    actor := COALESCE(
        NULLIF(current_setting('hsm.' || p_aggregate_kind || '_event_actor', true), ''),
        session_user
    );
    reason := NULLIF(
        current_setting('hsm.' || p_aggregate_kind || '_event_reason', true), ''
    );
    source_revision := NULLIF(
        current_setting('hsm.' || p_aggregate_kind || '_event_source_revision', true), ''
    );

    EXECUTE format(
        'INSERT INTO public.%I(
             company_id, %I, aggregate_version, event_type, schema_version,
             from_snapshot, snapshot, actor, reason, source_revision
         ) VALUES ($1,$2,$3,$4,1,$5,$6,$7,$8,$9)',
        mapping.event_table, mapping.aggregate_column
    ) USING
        p_company_id,
        p_aggregate_id,
        previous_event.aggregate_version + 1,
        next_event_type,
        p_from_snapshot,
        p_to_snapshot,
        actor,
        reason,
        source_revision;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_current_snapshot(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    projection_table TEXT;
    aggregate_column TEXT;
    snapshot JSONB;
BEGIN
    CASE p_aggregate_kind
        WHEN 'automation_job' THEN
            projection_table := 'automation_jobs';
            aggregate_column := 'id';
        WHEN 'runtime_daemon' THEN
            projection_table := 'runtime_daemons';
            aggregate_column := 'id';
        WHEN 'trigger_subscription' THEN
            projection_table := 'company_trigger_subscriptions';
            aggregate_column := 'id';
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;

    EXECUTE format(
        'SELECT to_jsonb(projection)
           FROM public.%I AS projection
          WHERE projection.company_id = $1
            AND projection.%I = $2',
        projection_table, aggregate_column
    ) INTO snapshot USING p_company_id, p_aggregate_id;
    RETURN snapshot;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_scheduler(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    FOR event_row IN EXECUTE format(
        'SELECT event.aggregate_version, event.event_type,
                event.from_snapshot, event.snapshot
           FROM public.%I AS event
          WHERE event.company_id = $1
            AND event.%I = $2
          ORDER BY event.aggregate_version',
        mapping.event_table, mapping.aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                '% event version gap: expected %, found %',
                p_aggregate_kind, expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.from_snapshot IS NOT NULL
           AND (event_row.from_snapshot ->> 'id' IS DISTINCT FROM p_aggregate_id::TEXT
                OR event_row.from_snapshot ->> 'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION '% predecessor identity does not match aggregate', p_aggregate_kind
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND (event_row.snapshot ->> 'id' IS DISTINCT FROM p_aggregate_id::TEXT
                OR event_row.snapshot ->> 'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION '% event identity does not match aggregate', p_aggregate_kind
                USING ERRCODE = 'check_violation';
        END IF;

        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM mapping.event_prefix || '_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION '% version 1 must be a complete baseline', p_aggregate_kind
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION '% history continues after deletion tombstone', p_aggregate_kind
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION '% predecessor mismatch at version %',
                    p_aggregate_kind, event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = mapping.event_prefix || '_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = mapping.event_prefix || '_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION '% unsupported event shape at version %',
                    p_aggregate_kind, event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION '% history not found', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_automation_job(
    p_company_id UUID, p_job_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('automation_job', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_replay_runtime_daemon(
    p_company_id UUID, p_daemon_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('runtime_daemon', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_replay_trigger_subscription(
    p_company_id UUID, p_subscription_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('trigger_subscription', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_scheduler_projection_drift(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS TABLE(
    aggregate_kind TEXT,
    company_id UUID,
    aggregate_id UUID,
    projected_snapshot JSONB,
    replayed_snapshot JSONB,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    replay_row RECORD;
    projection_snapshot JSONB;
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_row
      FROM public.company_replay_scheduler(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;
    projection_snapshot := public.company_scheduler_current_snapshot(
        p_aggregate_kind, p_company_id, p_aggregate_id
    );

    aggregate_kind := p_aggregate_kind;
    company_id := p_company_id;
    aggregate_id := p_aggregate_id;
    projected_snapshot := projection_snapshot;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projection_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted
             AND projection_snapshot IS NOT NULL
             AND projection_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted AND projection_snapshot IS NOT NULL THEN 'deleted_projection_present'
        WHEN projection_snapshot IS NULL THEN 'projection_missing'
        WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_automation_job_projection_drift(
    p_company_id UUID, p_job_id UUID
) RETURNS TABLE(
    company_id UUID, job_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE row_data RECORD;
BEGIN
    SELECT drift.company_id, drift.aggregate_id, drift.projected_snapshot,
           drift.replayed_snapshot, drift.aggregate_version,
           drift.has_drift, drift.drift_kind
      INTO row_data
      FROM public.company_scheduler_projection_drift(
          'automation_job', p_company_id, p_job_id
      ) AS drift;
    company_id := row_data.company_id;
    job_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_runtime_daemon_projection_drift(
    p_company_id UUID, p_daemon_id UUID
) RETURNS TABLE(
    company_id UUID, daemon_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE row_data RECORD;
BEGIN
    SELECT drift.company_id, drift.aggregate_id, drift.projected_snapshot,
           drift.replayed_snapshot, drift.aggregate_version,
           drift.has_drift, drift.drift_kind
      INTO row_data
      FROM public.company_scheduler_projection_drift(
          'runtime_daemon', p_company_id, p_daemon_id
      ) AS drift;
    company_id := row_data.company_id;
    daemon_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_trigger_subscription_projection_drift(
    p_company_id UUID, p_subscription_id UUID
) RETURNS TABLE(
    company_id UUID, subscription_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE row_data RECORD;
BEGIN
    SELECT drift.company_id, drift.aggregate_id, drift.projected_snapshot,
           drift.replayed_snapshot, drift.aggregate_version,
           drift.has_drift, drift.drift_kind
      INTO row_data
      FROM public.company_scheduler_projection_drift(
          'trigger_subscription', p_company_id, p_subscription_id
      ) AS drift;
    company_id := row_data.company_id;
    subscription_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

-- The row triggers are deliberately generic, but their identity checks are
-- explicit. A writer may advance status/liveness/delivery fields; it may not
-- move an aggregate to another tenant or silently change its semantic key.
CREATE OR REPLACE FUNCTION public.company_scheduler_projection_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE aggregate_kind TEXT;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'automation_jobs' THEN 'automation_job'
        WHEN 'runtime_daemons' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscriptions' THEN 'trigger_subscription'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported scheduler projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_scheduler_append_baseline(
        aggregate_kind, NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_projection_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE aggregate_kind TEXT;
    old_snapshot JSONB;
    new_snapshot JSONB;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'automation_jobs' THEN 'automation_job'
        WHEN 'runtime_daemons' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscriptions' THEN 'trigger_subscription'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported scheduler projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_projection_rebuild_authorized(aggregate_kind) THEN
        RETURN NEW;
    END IF;
    old_snapshot := to_jsonb(OLD);
    new_snapshot := to_jsonb(NEW);
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION '% aggregate identity is immutable', aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_TABLE_NAME = 'automation_jobs'
       AND (new_snapshot ->> 'kind' IS DISTINCT FROM old_snapshot ->> 'kind'
            OR new_snapshot ->> 'idempotency_key' IS DISTINCT FROM old_snapshot ->> 'idempotency_key') THEN
        RAISE EXCEPTION 'automation job semantic identity is immutable'
            USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'runtime_daemons'
          AND (new_snapshot ->> 'device_id' IS DISTINCT FROM old_snapshot ->> 'device_id'
               OR new_snapshot ->> 'agent_ref' IS DISTINCT FROM old_snapshot ->> 'agent_ref') THEN
        RAISE EXCEPTION 'runtime daemon semantic identity is immutable'
            USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'company_trigger_subscriptions'
          AND (new_snapshot ->> 'connector_key' IS DISTINCT FROM old_snapshot ->> 'connector_key'
               OR new_snapshot ->> 'provider_key' IS DISTINCT FROM old_snapshot ->> 'provider_key'
               OR new_snapshot ->> 'event_type' IS DISTINCT FROM old_snapshot ->> 'event_type'
               OR new_snapshot ->> 'action_type' IS DISTINCT FROM old_snapshot ->> 'action_type') THEN
        RAISE EXCEPTION 'trigger subscription semantic identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_scheduler_append_transition(
        aggregate_kind, NEW.company_id, NEW.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_projection_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE aggregate_kind TEXT;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'automation_jobs' THEN 'automation_job'
        WHEN 'runtime_daemons' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscriptions' THEN 'trigger_subscription'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported scheduler projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_projection_rebuild_authorized(aggregate_kind) THEN
        RETURN OLD;
    END IF;
    -- Parent-company cascade is the explicit tenant-erasure exception. The
    -- parent row is gone when PostgreSQL executes the child delete.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_scheduler_append_transition(
        aggregate_kind, OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_scheduler_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_scheduler_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_event_mapping(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_append_baseline(TEXT, UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_append_transition(TEXT, UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_current_snapshot(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_scheduler(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_projection_baseline_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_projection_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_projection_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_scheduler_events_forbid_mutation() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_automation_job_events_provenance_before_insert
    ON public.company_automation_job_events;
CREATE TRIGGER company_automation_job_events_provenance_before_insert
    BEFORE INSERT ON public.company_automation_job_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_runtime_daemon_events_provenance_before_insert
    ON public.company_runtime_daemon_events;
CREATE TRIGGER company_runtime_daemon_events_provenance_before_insert
    BEFORE INSERT ON public.company_runtime_daemon_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_trigger_subscription_events_provenance_before_insert
    ON public.company_trigger_subscription_events;
CREATE TRIGGER company_trigger_subscription_events_provenance_before_insert
    BEFORE INSERT ON public.company_trigger_subscription_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();

DROP TRIGGER IF EXISTS company_automation_jobs_baseline_after_insert
    ON public.automation_jobs;
CREATE TRIGGER company_automation_jobs_baseline_after_insert
    AFTER INSERT ON public.automation_jobs
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_automation_jobs_before_update
    ON public.automation_jobs;
CREATE TRIGGER company_automation_jobs_before_update
    BEFORE UPDATE ON public.automation_jobs
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_automation_jobs_before_delete
    ON public.automation_jobs;
CREATE TRIGGER company_automation_jobs_before_delete
    BEFORE DELETE ON public.automation_jobs
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();

DROP TRIGGER IF EXISTS company_runtime_daemons_baseline_after_insert
    ON public.runtime_daemons;
CREATE TRIGGER company_runtime_daemons_baseline_after_insert
    AFTER INSERT ON public.runtime_daemons
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_runtime_daemons_before_update
    ON public.runtime_daemons;
CREATE TRIGGER company_runtime_daemons_before_update
    BEFORE UPDATE ON public.runtime_daemons
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_runtime_daemons_before_delete
    ON public.runtime_daemons;
CREATE TRIGGER company_runtime_daemons_before_delete
    BEFORE DELETE ON public.runtime_daemons
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();

DROP TRIGGER IF EXISTS company_trigger_subscriptions_baseline_after_insert
    ON public.company_trigger_subscriptions;
CREATE TRIGGER company_trigger_subscriptions_baseline_after_insert
    AFTER INSERT ON public.company_trigger_subscriptions
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_trigger_subscriptions_before_update
    ON public.company_trigger_subscriptions;
CREATE TRIGGER company_trigger_subscriptions_before_update
    BEFORE UPDATE ON public.company_trigger_subscriptions
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_trigger_subscriptions_before_delete
    ON public.company_trigger_subscriptions;
CREATE TRIGGER company_trigger_subscriptions_before_delete
    BEFORE DELETE ON public.company_trigger_subscriptions
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();

DROP TRIGGER IF EXISTS company_automation_job_events_append_only
    ON public.company_automation_job_events;
CREATE TRIGGER company_automation_job_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_automation_job_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_runtime_daemons_events_append_only
    ON public.company_runtime_daemon_events;
CREATE TRIGGER company_runtime_daemons_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_runtime_daemon_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_trigger_subscription_events_append_only
    ON public.company_trigger_subscription_events;
CREATE TRIGGER company_trigger_subscription_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_trigger_subscription_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_automation_job_events',
        'company_runtime_daemon_events',
        'company_trigger_subscription_events'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', table_name);
        EXECUTE format('DROP POLICY IF EXISTS company_isolation ON public.%I', table_name);
        EXECUTE format(
            'CREATE POLICY company_isolation ON public.%I USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id())',
            table_name
        );
    END LOOP;
END
$$;

-- ── Scheduler replay checkpoints and privileged projection repair ───────────

CREATE OR REPLACE FUNCTION public.company_record_scheduler_replay_checkpoint(
    p_aggregate_kind TEXT,
    p_company_id UUID,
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
    mapping RECORD;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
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

    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_scheduler(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;
    EXECUTE format(
        'SELECT event.id
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC
          LIMIT 1',
        mapping.event_table, mapping.aggregate_column
    ) INTO source_event_id USING p_company_id, p_aggregate_id;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint % without canonical history', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND
       OR existing.aggregate_version IS DISTINCT FROM replay_version
       OR existing.snapshot IS DISTINCT FROM replay_snapshot
       OR existing.deleted IS DISTINCT FROM replay_deleted THEN
        RAISE EXCEPTION '% checkpoint request is bound to a different replay', p_aggregate_kind
            USING ERRCODE = 'check_violation';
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

CREATE OR REPLACE FUNCTION public.company_current_scheduler_replay_checkpoint(
    p_aggregate_kind TEXT,
    p_company_id UUID,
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
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head RECORD;
    mapping RECORD;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = p_aggregate_kind
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    EXECUTE format(
        'SELECT event.aggregate_version, event.id
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC
          LIMIT 1',
        mapping.event_table, mapping.aggregate_column
    ) INTO head USING p_company_id, p_aggregate_id;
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

CREATE OR REPLACE FUNCTION public.company_rebuild_scheduler_projection(
    p_aggregate_kind TEXT,
    p_company_id UUID,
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
    result JSONB;
    current_kind TEXT;
    current_idempotency_key TEXT;
    replay_kind TEXT;
    replay_idempotency_key TEXT;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'scheduler projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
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

    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_scheduler(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;

    IF p_aggregate_kind = 'automation_job' THEN
        SELECT EXISTS (
            SELECT 1 FROM public.automation_jobs
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
    ELSIF p_aggregate_kind = 'runtime_daemon' THEN
        SELECT EXISTS (
            SELECT 1 FROM public.runtime_daemons
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
    ELSIF p_aggregate_kind = 'trigger_subscription' THEN
        SELECT EXISTS (
            SELECT 1 FROM public.company_trigger_subscriptions
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
    ELSE
        RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    IF replay_deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted % projection cannot be repaired in place; use tenant/run erasure workflow',
                p_aggregate_kind USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        replay_kind := replay_snapshot ->> 'kind';
        replay_idempotency_key := replay_snapshot ->> 'idempotency_key';
        PERFORM set_config('hsm.projection_rebuild_kind', p_aggregate_kind, TRUE);

        IF p_aggregate_kind = 'automation_job' THEN
            IF projection_exists THEN
                SELECT job.kind, job.idempotency_key
                  INTO current_kind, current_idempotency_key
                  FROM public.automation_jobs AS job
                 WHERE job.company_id = p_company_id AND job.id = p_aggregate_id;
                IF current_kind IS DISTINCT FROM replay_kind
                   OR current_idempotency_key IS DISTINCT FROM replay_idempotency_key THEN
                    RAISE EXCEPTION 'automation job semantic identity drift cannot be repaired'
                        USING ERRCODE = 'check_violation';
                END IF;
                UPDATE public.automation_jobs AS job
                   SET status = replay_snapshot ->> 'status',
                       payload = COALESCE(replay_snapshot -> 'payload', '{}'::jsonb),
                       attempts = (replay_snapshot ->> 'attempts')::INT,
                       max_attempts = (replay_snapshot ->> 'max_attempts')::INT,
                       next_run_at = (replay_snapshot ->> 'next_run_at')::TIMESTAMPTZ,
                       last_error = replay_snapshot ->> 'last_error',
                       created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                       updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
                 WHERE job.company_id = p_company_id AND job.id = p_aggregate_id;
            ELSE
                INSERT INTO public.automation_jobs(
                    id, company_id, kind, status, payload, attempts, max_attempts,
                    next_run_at, last_error, idempotency_key, created_at, updated_at
                ) VALUES (
                    p_aggregate_id, p_company_id, replay_snapshot ->> 'kind',
                    replay_snapshot ->> 'status',
                    COALESCE(replay_snapshot -> 'payload', '{}'::jsonb),
                    (replay_snapshot ->> 'attempts')::INT,
                    (replay_snapshot ->> 'max_attempts')::INT,
                    (replay_snapshot ->> 'next_run_at')::TIMESTAMPTZ,
                    replay_snapshot ->> 'last_error',
                    replay_snapshot ->> 'idempotency_key',
                    (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                    (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
                );
            END IF;
        ELSIF p_aggregate_kind = 'runtime_daemon' THEN
            IF projection_exists THEN
                SELECT daemon.device_id, daemon.agent_ref
                  INTO current_kind, current_idempotency_key
                  FROM public.runtime_daemons AS daemon
                 WHERE daemon.company_id = p_company_id AND daemon.id = p_aggregate_id;
                IF current_kind IS DISTINCT FROM replay_snapshot ->> 'device_id'
                   OR current_idempotency_key IS DISTINCT FROM replay_snapshot ->> 'agent_ref' THEN
                    RAISE EXCEPTION 'runtime daemon semantic identity drift cannot be repaired'
                        USING ERRCODE = 'check_violation';
                END IF;
                UPDATE public.runtime_daemons AS daemon
                   SET host = replay_snapshot ->> 'host',
                       platform = replay_snapshot ->> 'platform',
                       detected_clis = COALESCE(replay_snapshot -> 'detected_clis', '[]'::jsonb),
                       poll_interval_secs = (replay_snapshot ->> 'poll_interval_secs')::INT,
                       status = replay_snapshot ->> 'status',
                       daemon_version = replay_snapshot ->> 'daemon_version',
                       metadata = COALESCE(replay_snapshot -> 'metadata', '{}'::jsonb),
                       execution_backend = replay_snapshot ->> 'execution_backend',
                       execution_endpoint = replay_snapshot ->> 'execution_endpoint',
                       registered_at = (replay_snapshot ->> 'registered_at')::TIMESTAMPTZ,
                       last_heartbeat_at = (replay_snapshot ->> 'last_heartbeat_at')::TIMESTAMPTZ
                 WHERE daemon.company_id = p_company_id AND daemon.id = p_aggregate_id;
            ELSE
                INSERT INTO public.runtime_daemons(
                    id, company_id, device_id, agent_ref, host, platform,
                    detected_clis, poll_interval_secs, status, daemon_version,
                    metadata, execution_backend, execution_endpoint,
                    registered_at, last_heartbeat_at
                ) VALUES (
                    p_aggregate_id, p_company_id, replay_snapshot ->> 'device_id',
                    replay_snapshot ->> 'agent_ref', replay_snapshot ->> 'host',
                    replay_snapshot ->> 'platform',
                    COALESCE(replay_snapshot -> 'detected_clis', '[]'::jsonb),
                    (replay_snapshot ->> 'poll_interval_secs')::INT,
                    replay_snapshot ->> 'status', replay_snapshot ->> 'daemon_version',
                    COALESCE(replay_snapshot -> 'metadata', '{}'::jsonb),
                    replay_snapshot ->> 'execution_backend',
                    replay_snapshot ->> 'execution_endpoint',
                    (replay_snapshot ->> 'registered_at')::TIMESTAMPTZ,
                    (replay_snapshot ->> 'last_heartbeat_at')::TIMESTAMPTZ
                );
            END IF;
        ELSE
            IF projection_exists THEN
                SELECT subscription.connector_key, subscription.provider_key
                  INTO current_kind, current_idempotency_key
                  FROM public.company_trigger_subscriptions AS subscription
                 WHERE subscription.company_id = p_company_id
                   AND subscription.id = p_aggregate_id;
                IF current_kind IS DISTINCT FROM replay_snapshot ->> 'connector_key'
                   OR current_idempotency_key IS DISTINCT FROM replay_snapshot ->> 'provider_key' THEN
                    RAISE EXCEPTION 'trigger subscription semantic identity drift cannot be repaired'
                        USING ERRCODE = 'check_violation';
                END IF;
                UPDATE public.company_trigger_subscriptions AS subscription
                   SET account_ref = replay_snapshot ->> 'account_ref',
                       event_type = replay_snapshot ->> 'event_type',
                       trigger_kind = replay_snapshot ->> 'trigger_kind',
                       filter_spec = COALESCE(replay_snapshot -> 'filter_spec', '{}'::jsonb),
                       action_type = replay_snapshot ->> 'action_type',
                       action_payload = COALESCE(replay_snapshot -> 'action_payload', '{}'::jsonb),
                       target_session_key = replay_snapshot ->> 'target_session_key',
                       status = replay_snapshot ->> 'status',
                       last_delivered_at = (replay_snapshot ->> 'last_delivered_at')::TIMESTAMPTZ,
                       last_error = replay_snapshot ->> 'last_error',
                       created_by = replay_snapshot ->> 'created_by',
                       created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                       updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ,
                       last_fired_at = (replay_snapshot ->> 'last_fired_at')::TIMESTAMPTZ
                 WHERE subscription.company_id = p_company_id
                   AND subscription.id = p_aggregate_id;
            ELSE
                INSERT INTO public.company_trigger_subscriptions(
                    id, company_id, connector_key, provider_key, account_ref,
                    event_type, trigger_kind, filter_spec, action_type,
                    action_payload, target_session_key, status, last_delivered_at,
                    last_error, created_by, created_at, updated_at, last_fired_at
                ) VALUES (
                    p_aggregate_id, p_company_id,
                    replay_snapshot ->> 'connector_key',
                    replay_snapshot ->> 'provider_key',
                    replay_snapshot ->> 'account_ref',
                    replay_snapshot ->> 'event_type',
                    replay_snapshot ->> 'trigger_kind',
                    COALESCE(replay_snapshot -> 'filter_spec', '{}'::jsonb),
                    replay_snapshot ->> 'action_type',
                    COALESCE(replay_snapshot -> 'action_payload', '{}'::jsonb),
                    replay_snapshot ->> 'target_session_key',
                    replay_snapshot ->> 'status',
                    (replay_snapshot ->> 'last_delivered_at')::TIMESTAMPTZ,
                    replay_snapshot ->> 'last_error',
                    replay_snapshot ->> 'created_by',
                    (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                    (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ,
                    (replay_snapshot ->> 'last_fired_at')::TIMESTAMPTZ
                );
            END IF;
        END IF;
    END IF;

    SELECT event.id
      INTO source_event_id
      FROM public.company_automation_job_events AS event
     WHERE p_aggregate_kind = 'automation_job'
       AND event.company_id = p_company_id AND event.job_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF p_aggregate_kind = 'runtime_daemon' THEN
        SELECT event.id INTO source_event_id
          FROM public.company_runtime_daemon_events AS event
         WHERE event.company_id = p_company_id AND event.daemon_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'trigger_subscription' THEN
        SELECT event.id INTO source_event_id
          FROM public.company_trigger_subscription_events AS event
         WHERE event.company_id = p_company_id
           AND event.subscription_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair % without canonical history', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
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

REVOKE ALL ON FUNCTION public.company_scheduler_projection_drift(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_automation_job_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_runtime_daemon_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_trigger_subscription_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_scheduler_replay_checkpoint(TEXT, UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_scheduler_replay_checkpoint(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_scheduler_projection(TEXT, UUID, UUID, UUID) FROM PUBLIC;

-- ── Scheduler stream-head export ────────────────────────────────────────────

CREATE OR REPLACE FUNCTION public.company_export_scheduler_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    aggregate_version BIGINT := 0;
    source_event_id UUID;
    head_hash TEXT := repeat('0', 64);
    frame JSONB;
BEGIN
    SELECT * INTO mapping
      FROM public.company_scheduler_event_mapping(p_aggregate_kind);
    IF p_company_id IS NULL OR p_aggregate_id IS NULL THEN
        RAISE EXCEPTION 'event-stream head export requires company_id and aggregate_id'
            USING ERRCODE = 'not_null_violation';
    END IF;
    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id,
                event.aggregate_version AS aggregate_version,
                to_jsonb(event) AS event_json
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version',
        mapping.event_table, mapping.aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'event-stream version gap for %/%: expected %, found %',
                p_aggregate_kind, p_aggregate_id,
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1',
            p_aggregate_kind,
            p_aggregate_id::TEXT,
            head_hash,
            event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        aggregate_version := event_row.aggregate_version;
        event_count := event_count + 1;
        expected_version := expected_version + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'event-stream history not found for %/%',
            p_aggregate_kind, p_aggregate_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind,
        'aggregate_id', p_aggregate_id,
        'aggregate_version', aggregate_version,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_export_scheduler_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;

-- Preserve the already-reviewed exporter byte-for-byte for old aggregates;
-- route only the new scheduler kinds through the matching typed ledger.
ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy_v7;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RETURN public.company_export_scheduler_event_stream_head(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v7(
        p_company_id, p_aggregate_kind, p_aggregate_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;

-- ── Schema registration and shared replay/repair routers ───────────────────

ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy_v7;

CREATE OR REPLACE FUNCTION public.company_register_scheduler_event_schema(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_decoder_ref TEXT,
    p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_event_family TEXT := regexp_replace(btrim(p_event_type), E'\.v[0-9]+$', '');
    normalized_decoder_ref TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster_ref TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration_ref TEXT := btrim(p_migration_ref);
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_aggregate_kind NOT IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RAISE EXCEPTION 'unsupported scheduler event aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = ''
       OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref, '') = ''
       OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref, '') = ''
       OR char_length(normalized_migration_ref) > 512 THEN
        RAISE EXCEPTION 'event schema identity or migration reference is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'unsupported event schema compatibility mode %', p_compatibility_mode
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder_ref
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster_ref
           OR existing.migration_ref IS DISTINCT FROM normalized_migration_ref THEN
            RAISE EXCEPTION 'event schema identity is already bound to different compatibility evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'aggregate_kind', existing.aggregate_kind,
            'event_type', existing.event_type,
            'schema_version', existing.schema_version,
            'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref,
            'migration_ref', existing.migration_ref,
            'idempotent', TRUE
        );
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline'
           OR p_predecessor_schema_version IS NOT NULL
           OR normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'schema version 1 must be a baseline without predecessor or upcaster'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version >= p_schema_version THEN
            RAISE EXCEPTION 'schema versions after v1 require an older predecessor and non-baseline mode'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.company_event_schema_registry AS predecessor
             WHERE predecessor.aggregate_kind = p_aggregate_kind
               AND regexp_replace(predecessor.event_type, E'\.v[0-9]+$', '') = normalized_event_family
               AND predecessor.schema_version = p_predecessor_schema_version
        ) THEN
            RAISE EXCEPTION 'event schema predecessor is not registered'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode = 'upcast' AND normalized_upcaster_ref IS NULL THEN
            RAISE EXCEPTION 'upcast schema versions require an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode <> 'upcast' AND normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'only upcast schema versions may declare an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder_ref, normalized_mode,
        p_predecessor_schema_version::SMALLINT,
        normalized_upcaster_ref, normalized_migration_ref
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind,
        'event_type', normalized_event_type,
        'schema_version', p_schema_version,
        'decoder_ref', normalized_decoder_ref,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster_ref,
        'migration_ref', normalized_migration_ref,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_decoder_ref TEXT,
    p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RETURN public.company_register_scheduler_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version,
            p_decoder_ref, p_compatibility_mode,
            p_predecessor_schema_version, p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v7(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_register_scheduler_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;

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
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RETURN QUERY
        SELECT current_scheduler.checkpoint_id, current_scheduler.snapshot,
               current_scheduler.aggregate_version, current_scheduler.deleted,
               current_scheduler.source_event_id
          FROM public.company_current_scheduler_replay_checkpoint(
              p_aggregate_kind, p_company_id, p_aggregate_id
          ) AS current_scheduler;
        RETURN;
    END IF;
    RETURN QUERY
    SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_memory_legacy_v5(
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
BEGIN
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RETURN public.company_record_scheduler_replay_checkpoint(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_memory_legacy_v5(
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
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription'
    ) THEN
        RETURN public.company_rebuild_scheduler_projection(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_memory_legacy_v5(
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
            public.company_register_scheduler_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_scheduler_replay_checkpoint(TEXT, UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_scheduler_projection(TEXT, UUID, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_scheduler(TEXT, UUID, UUID),
            public.company_replay_automation_job(UUID, UUID),
            public.company_replay_runtime_daemon(UUID, UUID),
            public.company_replay_trigger_subscription(UUID, UUID),
            public.company_scheduler_projection_drift(TEXT, UUID, UUID),
            public.company_automation_job_projection_drift(UUID, UUID),
            public.company_runtime_daemon_projection_drift(UUID, UUID),
            public.company_trigger_subscription_projection_drift(UUID, UUID),
            public.company_current_scheduler_replay_checkpoint(TEXT, UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_scheduler_event_stream_head(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_scheduler(TEXT, UUID, UUID),
            public.company_replay_automation_job(UUID, UUID),
            public.company_replay_runtime_daemon(UUID, UUID),
            public.company_replay_trigger_subscription(UUID, UUID),
            public.company_scheduler_projection_drift(TEXT, UUID, UUID),
            public.company_automation_job_projection_drift(UUID, UUID),
            public.company_runtime_daemon_projection_drift(UUID, UUID),
            public.company_trigger_subscription_projection_drift(UUID, UUID),
            public.company_current_scheduler_replay_checkpoint(TEXT, UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_scheduler_event_stream_head(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_automation_job_events',
        'company_runtime_daemon_events',
        'company_trigger_subscription_events'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
            EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly', table_name);
        END IF;
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
            EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_runtime', table_name);
        END IF;
    END LOOP;
END
$$;
