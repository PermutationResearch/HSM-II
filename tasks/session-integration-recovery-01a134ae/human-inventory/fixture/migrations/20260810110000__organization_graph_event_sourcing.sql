-- Immutable organization-graph history.
--
-- DRI assignments and agent squads are product/org authority projections.  The
-- coordination-only agent_channel_members and shared_thread_sessions surfaces
-- intentionally remain ordinary projections; they are not canonical org
-- authority and are outside this event-sourcing lane.

-- Extend the closed-world registries used by the shared replay/checkpoint and
-- externally-attested event-stream routers.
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
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member'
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
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('dri_assignment', 'dri_assignment_baseline.v1', 1,
        'company_replay_dri_assignment', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('dri_assignment', 'dri_assignment_changed.v1', 1,
        'company_replay_dri_assignment', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('dri_assignment', 'dri_assignment_deleted.v1', 1,
        'company_replay_dri_assignment', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad', 'agent_squad_baseline.v1', 1,
        'company_replay_agent_squad', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad', 'agent_squad_changed.v1', 1,
        'company_replay_agent_squad', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad', 'agent_squad_deleted.v1', 1,
        'company_replay_agent_squad', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad_member', 'agent_squad_member_baseline.v1', 1,
        'company_replay_agent_squad_member', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad_member', 'agent_squad_member_changed.v1', 1,
        'company_replay_agent_squad_member', 'baseline', NULL, NULL,
        'migration:20260810110000'),
    ('agent_squad_member', 'agent_squad_member_deleted.v1', 1,
        'company_replay_agent_squad_member', 'baseline', NULL, NULL,
        'migration:20260810110000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_org_snapshot_is_valid(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_snapshot IS NULL OR jsonb_typeof(p_snapshot) <> 'object' THEN FALSE
        WHEN p_aggregate_kind = 'dri_assignment' THEN
            p_snapshot ?& ARRAY[
                'id', 'company_id', 'dri_key', 'display_name', 'agent_ref',
                'domains', 'authority', 'tenure_kind', 'valid_from',
                'valid_until', 'paperclip_dri_id', 'created_at', 'updated_at'
            ]
            AND jsonb_typeof(p_snapshot -> 'id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'dri_key') = 'string'
            AND jsonb_typeof(p_snapshot -> 'display_name') = 'string'
            AND jsonb_typeof(p_snapshot -> 'agent_ref') = 'string'
            AND jsonb_typeof(p_snapshot -> 'domains') = 'array'
            AND jsonb_typeof(p_snapshot -> 'authority') = 'object'
            AND jsonb_typeof(p_snapshot -> 'tenure_kind') = 'string'
            AND jsonb_typeof(p_snapshot -> 'valid_from') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'valid_until') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'paperclip_dri_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
            AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
        WHEN p_aggregate_kind = 'agent_squad' THEN
            p_snapshot ?& ARRAY[
                'id', 'company_id', 'slug', 'name', 'description',
                'leader_agent_id', 'routing_policy', 'status',
                'created_at', 'updated_at'
            ]
            AND jsonb_typeof(p_snapshot -> 'id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'slug') = 'string'
            AND jsonb_typeof(p_snapshot -> 'name') = 'string'
            AND jsonb_typeof(p_snapshot -> 'description') = 'string'
            AND jsonb_typeof(p_snapshot -> 'leader_agent_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'routing_policy') = 'object'
            AND jsonb_typeof(p_snapshot -> 'status') = 'string'
            AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
            AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
        WHEN p_aggregate_kind = 'agent_squad_member' THEN
            p_snapshot ?& ARRAY[
                'id', 'company_id', 'squad_id', 'member_agent_id', 'member_ref',
                'role', 'routing_weight', 'status', 'created_at', 'updated_at'
            ]
            AND jsonb_typeof(p_snapshot -> 'id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'squad_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'member_agent_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'member_ref') = 'string'
            AND jsonb_typeof(p_snapshot -> 'role') = 'string'
            AND jsonb_typeof(p_snapshot -> 'routing_weight') = 'number'
            AND jsonb_typeof(p_snapshot -> 'status') = 'string'
            AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
            AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
        ELSE FALSE
    END
$$;

-- Each ledger stores the complete projection row image.  Aggregate IDs are
-- intentionally not foreign keys: deletion tombstones must outlive the cache.
CREATE TABLE public.company_dri_assignment_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    dri_assignment_id UUID NOT NULL,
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
    CONSTRAINT company_dri_assignment_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_dri_assignment_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_dri_assignment_events_kind_chk
        CHECK (event_type IN (
            'dri_assignment_baseline.v1', 'dri_assignment_changed.v1',
            'dri_assignment_deleted.v1'
        )),
    CONSTRAINT company_dri_assignment_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_dri_assignment_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_dri_assignment_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_dri_assignment_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_dri_assignment_events_shape_chk
        CHECK (
            (event_type = 'dri_assignment_baseline.v1'
                AND aggregate_version = 1 AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'dri_assignment_changed.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'dri_assignment_deleted.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_dri_assignment_events_snapshot_chk
        CHECK ((from_snapshot IS NULL OR public.company_org_snapshot_is_valid('dri_assignment', from_snapshot))
            AND (snapshot IS NULL OR public.company_org_snapshot_is_valid('dri_assignment', snapshot))),
    CONSTRAINT company_dri_assignment_events_version_uq
        UNIQUE (company_id, dri_assignment_id, aggregate_version)
);
CREATE INDEX company_dri_assignment_events_replay_idx
    ON public.company_dri_assignment_events(company_id, dri_assignment_id, aggregate_version);
CREATE UNIQUE INDEX company_dri_assignment_events_idempotency_uq
    ON public.company_dri_assignment_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE TABLE public.company_agent_squad_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    squad_id          UUID NOT NULL,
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
    CONSTRAINT company_agent_squad_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_agent_squad_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_agent_squad_events_kind_chk
        CHECK (event_type IN (
            'agent_squad_baseline.v1', 'agent_squad_changed.v1',
            'agent_squad_deleted.v1'
        )),
    CONSTRAINT company_agent_squad_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_agent_squad_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_agent_squad_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_agent_squad_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_agent_squad_events_shape_chk
        CHECK (
            (event_type = 'agent_squad_baseline.v1'
                AND aggregate_version = 1 AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'agent_squad_changed.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'agent_squad_deleted.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_agent_squad_events_snapshot_chk
        CHECK ((from_snapshot IS NULL OR public.company_org_snapshot_is_valid('agent_squad', from_snapshot))
            AND (snapshot IS NULL OR public.company_org_snapshot_is_valid('agent_squad', snapshot))),
    CONSTRAINT company_agent_squad_events_version_uq
        UNIQUE (company_id, squad_id, aggregate_version)
);
CREATE INDEX company_agent_squad_events_replay_idx
    ON public.company_agent_squad_events(company_id, squad_id, aggregate_version);
CREATE UNIQUE INDEX company_agent_squad_events_idempotency_uq
    ON public.company_agent_squad_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE TABLE public.company_agent_squad_member_events (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    squad_member_id       UUID NOT NULL,
    aggregate_version     BIGINT NOT NULL,
    event_type            TEXT NOT NULL,
    schema_version        SMALLINT NOT NULL DEFAULT 1,
    from_snapshot         JSONB,
    snapshot              JSONB,
    actor                 TEXT NOT NULL,
    reason                TEXT,
    source_revision       TEXT,
    causation_id          UUID,
    correlation_id        UUID,
    idempotency_key       TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_agent_squad_member_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_agent_squad_member_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_agent_squad_member_events_kind_chk
        CHECK (event_type IN (
            'agent_squad_member_baseline.v1', 'agent_squad_member_changed.v1',
            'agent_squad_member_deleted.v1'
        )),
    CONSTRAINT company_agent_squad_member_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_agent_squad_member_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_agent_squad_member_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_agent_squad_member_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_agent_squad_member_events_shape_chk
        CHECK (
            (event_type = 'agent_squad_member_baseline.v1'
                AND aggregate_version = 1 AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'agent_squad_member_changed.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'agent_squad_member_deleted.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_agent_squad_member_events_snapshot_chk
        CHECK ((from_snapshot IS NULL OR public.company_org_snapshot_is_valid('agent_squad_member', from_snapshot))
            AND (snapshot IS NULL OR public.company_org_snapshot_is_valid('agent_squad_member', snapshot))),
    CONSTRAINT company_agent_squad_member_events_version_uq
        UNIQUE (company_id, squad_member_id, aggregate_version)
);
CREATE INDEX company_agent_squad_member_events_replay_idx
    ON public.company_agent_squad_member_events(company_id, squad_member_id, aggregate_version);
CREATE UNIQUE INDEX company_agent_squad_member_events_idempotency_uq
    ON public.company_agent_squad_member_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_dri_assignment_events IS
    'Canonical immutable complete dri_assignments row snapshots, including Paperclip provenance fields.';
COMMENT ON TABLE public.company_agent_squad_events IS
    'Canonical immutable complete company_agent_squads row snapshots.';
COMMENT ON TABLE public.company_agent_squad_member_events IS
    'Canonical immutable complete company_agent_squad_members row snapshots.';

-- Existing projections receive truthful migration-boundary baselines before
-- their row triggers are installed, so no baseline is doubled.
INSERT INTO public.company_dri_assignment_events(
    company_id, dri_assignment_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT assignment.company_id, assignment.id, 1,
       'dri_assignment_baseline.v1', 1, NULL, to_jsonb(assignment),
       'migration:20260810110000', 'migration boundary baseline', '20260810110000'
  FROM public.dri_assignments AS assignment
 ORDER BY assignment.company_id, assignment.id;

INSERT INTO public.company_agent_squad_events(
    company_id, squad_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT squad.company_id, squad.id, 1,
       'agent_squad_baseline.v1', 1, NULL, to_jsonb(squad),
       'migration:20260810110000', 'migration boundary baseline', '20260810110000'
  FROM public.company_agent_squads AS squad
 ORDER BY squad.company_id, squad.id;

INSERT INTO public.company_agent_squad_member_events(
    company_id, squad_member_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT member.company_id, member.id, 1,
       'agent_squad_member_baseline.v1', 1, NULL, to_jsonb(member),
       'migration:20260810110000', 'migration boundary baseline', '20260810110000'
  FROM public.company_agent_squad_members AS member
 ORDER BY member.company_id, member.id;

-- Keep the common scheduler dispatcher authoritative for the three new lanes.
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
        WHEN 'review_annotation' THEN
            event_table := 'company_review_annotation_events';
            aggregate_column := 'annotation_id';
            event_prefix := 'review_annotation';
        WHEN 'dri_assignment' THEN
            event_table := 'company_dri_assignment_events';
            aggregate_column := 'dri_assignment_id';
            event_prefix := 'dri_assignment';
        WHEN 'agent_squad' THEN
            event_table := 'company_agent_squad_events';
            aggregate_column := 'squad_id';
            event_prefix := 'agent_squad';
        WHEN 'agent_squad_member' THEN
            event_table := 'company_agent_squad_member_events';
            aggregate_column := 'squad_member_id';
            event_prefix := 'agent_squad_member';
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
END
$$;

-- The scheduler provenance helper is shared by the typed event ledgers.  This
-- replacement preserves every prior table mapping and adds only the graph
-- event tables below.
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
        WHEN 'company_review_annotation_events' THEN 'review_annotation'
        WHEN 'company_dri_assignment_events' THEN 'dri_assignment'
        WHEN 'company_agent_squad_events' THEN 'agent_squad'
        WHEN 'company_agent_squad_member_events' THEN 'agent_squad_member'
        ELSE NULL
    END;
    IF v_aggregate_kind IS NULL
       OR NOT EXISTS (
           SELECT 1 FROM public.company_event_schema_registry AS schema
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
        WHEN 'automation_job' THEN projection_table := 'automation_jobs'; aggregate_column := 'id';
        WHEN 'runtime_daemon' THEN projection_table := 'runtime_daemons'; aggregate_column := 'id';
        WHEN 'trigger_subscription' THEN projection_table := 'company_trigger_subscriptions'; aggregate_column := 'id';
        WHEN 'review_annotation' THEN projection_table := 'company_os_review_annotations'; aggregate_column := 'id';
        WHEN 'dri_assignment' THEN projection_table := 'dri_assignments'; aggregate_column := 'id';
        WHEN 'agent_squad' THEN projection_table := 'company_agent_squads'; aggregate_column := 'id';
        WHEN 'agent_squad_member' THEN projection_table := 'company_agent_squad_members'; aggregate_column := 'id';
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
    EXECUTE format(
        'SELECT to_jsonb(projection) FROM public.%I AS projection
          WHERE projection.company_id=$1 AND projection.%I=$2',
        projection_table, aggregate_column
    ) INTO snapshot USING p_company_id, p_aggregate_id;
    RETURN snapshot;
END
$$;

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
        WHEN 'company_os_review_annotations' THEN 'review_annotation'
        WHEN 'dri_assignments' THEN 'dri_assignment'
        WHEN 'company_agent_squads' THEN 'agent_squad'
        WHEN 'company_agent_squad_members' THEN 'agent_squad_member'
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
DECLARE
    aggregate_kind TEXT;
    old_snapshot JSONB;
    new_snapshot JSONB;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'automation_jobs' THEN 'automation_job'
        WHEN 'runtime_daemons' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscriptions' THEN 'trigger_subscription'
        WHEN 'company_os_review_annotations' THEN 'review_annotation'
        WHEN 'dri_assignments' THEN 'dri_assignment'
        WHEN 'company_agent_squads' THEN 'agent_squad'
        WHEN 'company_agent_squad_members' THEN 'agent_squad_member'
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
    ELSIF TG_TABLE_NAME = 'automation_jobs'
          AND (new_snapshot ->> 'kind' IS DISTINCT FROM old_snapshot ->> 'kind'
               OR new_snapshot ->> 'idempotency_key' IS DISTINCT FROM old_snapshot ->> 'idempotency_key') THEN
        RAISE EXCEPTION 'automation job semantic identity is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'runtime_daemons'
          AND (new_snapshot ->> 'device_id' IS DISTINCT FROM old_snapshot ->> 'device_id'
               OR new_snapshot ->> 'agent_ref' IS DISTINCT FROM old_snapshot ->> 'agent_ref') THEN
        RAISE EXCEPTION 'runtime daemon semantic identity is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'company_trigger_subscriptions'
          AND (new_snapshot ->> 'connector_key' IS DISTINCT FROM old_snapshot ->> 'connector_key'
               OR new_snapshot ->> 'provider_key' IS DISTINCT FROM old_snapshot ->> 'provider_key'
               OR new_snapshot ->> 'event_type' IS DISTINCT FROM old_snapshot ->> 'event_type'
               OR new_snapshot ->> 'action_type' IS DISTINCT FROM old_snapshot ->> 'action_type') THEN
        RAISE EXCEPTION 'trigger subscription semantic identity is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'company_os_review_annotations'
          AND (new_snapshot ->> 'idempotency_key' IS DISTINCT FROM old_snapshot ->> 'idempotency_key'
               OR new_snapshot ->> 'principal' IS DISTINCT FROM old_snapshot ->> 'principal') THEN
        RAISE EXCEPTION 'review annotation semantic identity is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'dri_assignments'
          AND new_snapshot ->> 'dri_key' IS DISTINCT FROM old_snapshot ->> 'dri_key' THEN
        RAISE EXCEPTION 'dri assignment key is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'company_agent_squads'
          AND new_snapshot ->> 'slug' IS DISTINCT FROM old_snapshot ->> 'slug' THEN
        RAISE EXCEPTION 'agent squad slug is immutable' USING ERRCODE = 'check_violation';
    ELSIF TG_TABLE_NAME = 'company_agent_squad_members'
          AND (new_snapshot ->> 'squad_id' IS DISTINCT FROM old_snapshot ->> 'squad_id'
               OR new_snapshot ->> 'member_agent_id' IS DISTINCT FROM old_snapshot ->> 'member_agent_id') THEN
        RAISE EXCEPTION 'agent squad member identity is immutable' USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_scheduler_append_transition(
        aggregate_kind, NEW.company_id, NEW.id, old_snapshot, new_snapshot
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
        WHEN 'company_os_review_annotations' THEN 'review_annotation'
        WHEN 'dri_assignments' THEN 'dri_assignment'
        WHEN 'company_agent_squads' THEN 'agent_squad'
        WHEN 'company_agent_squad_members' THEN 'agent_squad_member'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported scheduler projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_projection_rebuild_authorized(aggregate_kind) THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_scheduler_append_transition(
        aggregate_kind, OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

-- Tenant/reference guards close the graph's cross-company edges.  The base
-- schema's single-column FKs cannot express these composite invariants.
CREATE OR REPLACE FUNCTION public.company_agent_squad_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.leader_agent_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.company_agents AS agent
            WHERE agent.company_id = NEW.company_id
              AND agent.id = NEW.leader_agent_id
       ) THEN
        RAISE EXCEPTION 'agent squad leader must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_squad_member_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agent_squads AS squad
         WHERE squad.company_id = NEW.company_id AND squad.id = NEW.squad_id
    ) THEN
        RAISE EXCEPTION 'agent squad member squad must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF NEW.member_agent_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.company_agents AS agent
            WHERE agent.company_id = NEW.company_id
              AND agent.id = NEW.member_agent_id
       ) THEN
        RAISE EXCEPTION 'agent squad member agent must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_dri_assignments_baseline_after_insert
    ON public.dri_assignments;
CREATE TRIGGER company_dri_assignments_baseline_after_insert
    AFTER INSERT ON public.dri_assignments
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_dri_assignments_before_update ON public.dri_assignments;
CREATE TRIGGER company_dri_assignments_before_update
    BEFORE UPDATE ON public.dri_assignments
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_dri_assignments_before_delete ON public.dri_assignments;
CREATE TRIGGER company_dri_assignments_before_delete
    BEFORE DELETE ON public.dri_assignments
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();

DROP TRIGGER IF EXISTS company_agent_squads_baseline_after_insert
    ON public.company_agent_squads;
CREATE TRIGGER company_agent_squads_baseline_after_insert
    AFTER INSERT ON public.company_agent_squads
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_agent_squads_before_update ON public.company_agent_squads;
CREATE TRIGGER company_agent_squads_before_update
    BEFORE UPDATE ON public.company_agent_squads
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_agent_squads_before_delete ON public.company_agent_squads;
CREATE TRIGGER company_agent_squads_before_delete
    BEFORE DELETE ON public.company_agent_squads
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();
DROP TRIGGER IF EXISTS company_agent_squads_tenant_guard ON public.company_agent_squads;
CREATE TRIGGER company_agent_squads_tenant_guard
    BEFORE INSERT OR UPDATE OF company_id, leader_agent_id ON public.company_agent_squads
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_squad_tenant_guard();

DROP TRIGGER IF EXISTS company_agent_squad_members_baseline_after_insert
    ON public.company_agent_squad_members;
CREATE TRIGGER company_agent_squad_members_baseline_after_insert
    AFTER INSERT ON public.company_agent_squad_members
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_agent_squad_members_before_update
    ON public.company_agent_squad_members;
CREATE TRIGGER company_agent_squad_members_before_update
    BEFORE UPDATE ON public.company_agent_squad_members
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_agent_squad_members_before_delete
    ON public.company_agent_squad_members;
CREATE TRIGGER company_agent_squad_members_before_delete
    BEFORE DELETE ON public.company_agent_squad_members
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();
DROP TRIGGER IF EXISTS company_agent_squad_members_tenant_guard
    ON public.company_agent_squad_members;
CREATE TRIGGER company_agent_squad_members_tenant_guard
    BEFORE INSERT OR UPDATE OF company_id, squad_id, member_agent_id
    ON public.company_agent_squad_members
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_squad_member_tenant_guard();

DROP TRIGGER IF EXISTS company_dri_assignment_events_provenance_before_insert
    ON public.company_dri_assignment_events;
CREATE TRIGGER company_dri_assignment_events_provenance_before_insert
    BEFORE INSERT ON public.company_dri_assignment_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_agent_squad_events_provenance_before_insert
    ON public.company_agent_squad_events;
CREATE TRIGGER company_agent_squad_events_provenance_before_insert
    BEFORE INSERT ON public.company_agent_squad_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_agent_squad_member_events_provenance_before_insert
    ON public.company_agent_squad_member_events;
CREATE TRIGGER company_agent_squad_member_events_provenance_before_insert
    BEFORE INSERT ON public.company_agent_squad_member_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();

DROP TRIGGER IF EXISTS company_dri_assignment_events_append_only
    ON public.company_dri_assignment_events;
CREATE TRIGGER company_dri_assignment_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_dri_assignment_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_agent_squad_events_append_only
    ON public.company_agent_squad_events;
CREATE TRIGGER company_agent_squad_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_agent_squad_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_agent_squad_member_events_append_only
    ON public.company_agent_squad_member_events;
CREATE TRIGGER company_agent_squad_member_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_agent_squad_member_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_dri_assignment_events',
        'company_agent_squad_events',
        'company_agent_squad_member_events'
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

-- Deterministic typed replay and drift wrappers share the scheduler replay
-- engine, which checks contiguous versions, predecessor equality, identity,
-- and terminal tombstone semantics.
CREATE OR REPLACE FUNCTION public.company_replay_dri_assignment(
    p_company_id UUID, p_dri_assignment_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('dri_assignment', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_replay_agent_squad(
    p_company_id UUID, p_squad_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('agent_squad', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_replay_agent_squad_member(
    p_company_id UUID, p_squad_member_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('agent_squad_member', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_dri_assignment_projection_drift(
    p_company_id UUID, p_dri_assignment_id UUID
) RETURNS TABLE(
    company_id UUID, dri_assignment_id UUID, projected_snapshot JSONB,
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
          'dri_assignment', p_company_id, p_dri_assignment_id
      ) AS drift;
    company_id := row_data.company_id;
    dri_assignment_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_squad_projection_drift(
    p_company_id UUID, p_squad_id UUID
) RETURNS TABLE(
    company_id UUID, squad_id UUID, projected_snapshot JSONB,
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
          'agent_squad', p_company_id, p_squad_id
      ) AS drift;
    company_id := row_data.company_id;
    squad_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_squad_member_projection_drift(
    p_company_id UUID, p_squad_member_id UUID
) RETURNS TABLE(
    company_id UUID, squad_member_id UUID, projected_snapshot JSONB,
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
          'agent_squad_member', p_company_id, p_squad_member_id
      ) AS drift;
    company_id := row_data.company_id;
    squad_member_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

-- Privileged projection repair.  Canonical graph events are never edited;
-- this function only rewrites the hot projection and records an append-only
-- repair receipt.  Request IDs make retries idempotent.
CREATE OR REPLACE FUNCTION public.company_rebuild_org_projection(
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
    projection_table TEXT;
    result JSONB;
    current_identity TEXT;
    replay_identity TEXT;
BEGIN
    IF p_aggregate_kind NOT IN ('dri_assignment', 'agent_squad', 'agent_squad_member') THEN
        RAISE EXCEPTION 'unsupported organization graph repair kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'organization graph projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;

    projection_table := CASE p_aggregate_kind
        WHEN 'dri_assignment' THEN 'dri_assignments'
        WHEN 'agent_squad' THEN 'company_agent_squads'
        ELSE 'company_agent_squad_members'
    END;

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
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM public.%I WHERE company_id=$1 AND id=$2)',
        projection_table
    ) INTO projection_exists USING p_company_id, p_aggregate_id;

    PERFORM set_config('hsm.projection_rebuild_kind', p_aggregate_kind, TRUE);
    IF replay_deleted THEN
        IF projection_exists THEN
            EXECUTE format(
                'DELETE FROM public.%I WHERE company_id=$1 AND id=$2', projection_table
            ) USING p_company_id, p_aggregate_id;
        END IF;
    ELSIF p_aggregate_kind = 'dri_assignment' THEN
        replay_identity := replay_snapshot ->> 'dri_key';
        IF projection_exists THEN
            SELECT assignment.dri_key INTO current_identity
              FROM public.dri_assignments AS assignment
             WHERE assignment.company_id = p_company_id AND assignment.id = p_aggregate_id;
            IF current_identity IS DISTINCT FROM replay_identity THEN
                RAISE EXCEPTION 'dri assignment semantic identity drift cannot be repaired'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.dri_assignments AS assignment
               SET display_name = replay_snapshot ->> 'display_name',
                   agent_ref = replay_snapshot ->> 'agent_ref',
                   domains = ARRAY(SELECT jsonb_array_elements_text(replay_snapshot -> 'domains')),
                   authority = COALESCE(replay_snapshot -> 'authority', '{}'::jsonb),
                   tenure_kind = replay_snapshot ->> 'tenure_kind',
                   valid_from = (replay_snapshot ->> 'valid_from')::TIMESTAMPTZ,
                   valid_until = (replay_snapshot ->> 'valid_until')::TIMESTAMPTZ,
                   paperclip_dri_id = replay_snapshot ->> 'paperclip_dri_id',
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE assignment.company_id = p_company_id AND assignment.id = p_aggregate_id;
        ELSE
            INSERT INTO public.dri_assignments(
                id, company_id, dri_key, display_name, agent_ref, domains,
                authority, tenure_kind, valid_from, valid_until, paperclip_dri_id,
                created_at, updated_at
            ) VALUES (
                p_aggregate_id, p_company_id, replay_snapshot ->> 'dri_key',
                replay_snapshot ->> 'display_name', replay_snapshot ->> 'agent_ref',
                ARRAY(SELECT jsonb_array_elements_text(replay_snapshot -> 'domains')),
                COALESCE(replay_snapshot -> 'authority', '{}'::jsonb),
                replay_snapshot ->> 'tenure_kind',
                (replay_snapshot ->> 'valid_from')::TIMESTAMPTZ,
                (replay_snapshot ->> 'valid_until')::TIMESTAMPTZ,
                replay_snapshot ->> 'paperclip_dri_id',
                (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
            );
        END IF;
    ELSIF p_aggregate_kind = 'agent_squad' THEN
        replay_identity := replay_snapshot ->> 'slug';
        IF projection_exists THEN
            SELECT squad.slug INTO current_identity
              FROM public.company_agent_squads AS squad
             WHERE squad.company_id = p_company_id AND squad.id = p_aggregate_id;
            IF current_identity IS DISTINCT FROM replay_identity THEN
                RAISE EXCEPTION 'agent squad semantic identity drift cannot be repaired'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.company_agent_squads AS squad
               SET name = replay_snapshot ->> 'name',
                   description = replay_snapshot ->> 'description',
                   leader_agent_id = (replay_snapshot ->> 'leader_agent_id')::UUID,
                   routing_policy = COALESCE(replay_snapshot -> 'routing_policy', '{}'::jsonb),
                   status = replay_snapshot ->> 'status',
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE squad.company_id = p_company_id AND squad.id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_agent_squads(
                id, company_id, slug, name, description, leader_agent_id,
                routing_policy, status, created_at, updated_at
            ) VALUES (
                p_aggregate_id, p_company_id, replay_snapshot ->> 'slug',
                replay_snapshot ->> 'name', replay_snapshot ->> 'description',
                (replay_snapshot ->> 'leader_agent_id')::UUID,
                COALESCE(replay_snapshot -> 'routing_policy', '{}'::jsonb),
                replay_snapshot ->> 'status',
                (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
            );
        END IF;
    ELSE
        replay_identity := concat_ws(':', replay_snapshot ->> 'squad_id',
                                     replay_snapshot ->> 'member_agent_id');
        IF projection_exists THEN
            SELECT concat_ws(':', member.squad_id, member.member_agent_id)
              INTO current_identity
              FROM public.company_agent_squad_members AS member
             WHERE member.company_id = p_company_id AND member.id = p_aggregate_id;
            IF current_identity IS DISTINCT FROM replay_identity THEN
                RAISE EXCEPTION 'agent squad member semantic identity drift cannot be repaired'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.company_agent_squad_members AS member
               SET member_ref = replay_snapshot ->> 'member_ref',
                   role = replay_snapshot ->> 'role',
                   routing_weight = (replay_snapshot ->> 'routing_weight')::INTEGER,
                   status = replay_snapshot ->> 'status',
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE member.company_id = p_company_id AND member.id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_agent_squad_members(
                id, company_id, squad_id, member_agent_id, member_ref, role,
                routing_weight, status, created_at, updated_at
            ) VALUES (
                p_aggregate_id, p_company_id,
                (replay_snapshot ->> 'squad_id')::UUID,
                (replay_snapshot ->> 'member_agent_id')::UUID,
                replay_snapshot ->> 'member_ref', replay_snapshot ->> 'role',
                (replay_snapshot ->> 'routing_weight')::INTEGER,
                replay_snapshot ->> 'status',
                (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
            );
        END IF;
    END IF;

    SELECT event.id
      INTO source_event_id
      FROM public.company_dri_assignment_events AS event
     WHERE p_aggregate_kind = 'dri_assignment'
       AND event.company_id = p_company_id
       AND event.dri_assignment_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF p_aggregate_kind = 'agent_squad' THEN
        SELECT event.id INTO source_event_id
          FROM public.company_agent_squad_events AS event
         WHERE event.company_id = p_company_id AND event.squad_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'agent_squad_member' THEN
        SELECT event.id INTO source_event_id
          FROM public.company_agent_squad_member_events AS event
         WHERE event.company_id = p_company_id AND event.squad_member_id = p_aggregate_id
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

CREATE OR REPLACE FUNCTION public.company_rebuild_dri_assignment_projection(
    p_company_id UUID, p_dri_assignment_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$ SELECT public.company_rebuild_org_projection('dri_assignment', $1, $2, $3) $$;

CREATE OR REPLACE FUNCTION public.company_rebuild_agent_squad_projection(
    p_company_id UUID, p_squad_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$ SELECT public.company_rebuild_org_projection('agent_squad', $1, $2, $3) $$;

CREATE OR REPLACE FUNCTION public.company_rebuild_agent_squad_member_projection(
    p_company_id UUID, p_squad_member_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$ SELECT public.company_rebuild_org_projection('agent_squad_member', $1, $2, $3) $$;

-- The scheduler repair implementation predates the organization graph. Keep
-- it byte-for-byte for existing scheduler kinds and route only the new graph
-- kinds through the typed repair function above.
ALTER FUNCTION public.company_rebuild_scheduler_projection(
    TEXT, UUID, UUID, UUID
) RENAME TO company_rebuild_scheduler_projection_legacy_v8;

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
BEGIN
    IF p_aggregate_kind IN ('dri_assignment', 'agent_squad', 'agent_squad_member') THEN
        RETURN public.company_rebuild_org_projection(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_scheduler_projection_legacy_v8(
        p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_org_replay_checkpoint(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_record_scheduler_replay_checkpoint(
        $1, $2, $3, $4
    )
$$;

CREATE OR REPLACE FUNCTION public.company_current_org_replay_checkpoint(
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
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT *
      FROM public.company_current_scheduler_replay_checkpoint($1, $2, $3)
$$;

-- Add graph kinds to the admin schema-registration dispatcher while retaining
-- the prior scheduler implementation for its original aggregates.
ALTER FUNCTION public.company_register_scheduler_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_scheduler_event_schema_legacy_v8;

CREATE OR REPLACE FUNCTION public.company_register_org_event_schema(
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
    IF p_aggregate_kind NOT IN ('dri_assignment', 'agent_squad', 'agent_squad_member') THEN
        RAISE EXCEPTION 'unsupported organization graph event aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = '' OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref, '') = '' OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref, '') = '' OR char_length(normalized_migration_ref) > 512 THEN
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
BEGIN
    IF p_aggregate_kind IN ('dri_assignment', 'agent_squad', 'agent_squad_member') THEN
        RETURN public.company_register_org_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_scheduler_event_schema_legacy_v8(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

-- Shared external-head exporter: old aggregates still delegate to their
-- reviewed legacy exporter, while all scheduler/graph ledgers use the common
-- deterministic hash implementation and mapping above.
CREATE OR REPLACE FUNCTION public.company_export_org_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_export_scheduler_event_stream_head($1, $2, $3)
$$;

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
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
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

-- Shared schema-registration dispatcher.  The graph kinds enter through the
-- scheduler-compatible admin route; every pre-existing kind retains its
-- existing compatibility contract implementation.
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
    IF p_aggregate_kind = 'review_annotation' THEN
        RETURN public.company_register_review_annotation_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'dri_assignment', 'agent_squad', 'agent_squad_member'
    ) THEN
        RETURN public.company_register_scheduler_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v7(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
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
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN QUERY
        SELECT current_tool.checkpoint_id, current_tool.snapshot,
               current_tool.aggregate_version, current_tool.deleted,
               current_tool.source_event_id
          FROM public.company_current_tool_execution_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_tool;
        RETURN;
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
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
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_record_tool_execution_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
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
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_rebuild_tool_execution_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'review_annotation' THEN
        RETURN public.company_rebuild_review_annotation_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'dri_assignment', 'agent_squad', 'agent_squad_member'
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

REVOKE ALL ON FUNCTION public.company_org_snapshot_is_valid(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_dri_assignment(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_agent_squad(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_agent_squad_member(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_dri_assignment_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_squad_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_squad_member_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_org_projection(TEXT, UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_dri_assignment_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_agent_squad_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_agent_squad_member_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_org_replay_checkpoint(TEXT, UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_org_replay_checkpoint(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_org_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_org_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_scheduler_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_dri_assignment_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_agent_squad_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_agent_squad_member_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_dri_assignment_events,
            public.company_agent_squad_events,
            public.company_agent_squad_member_events TO hsm_admin;
        GRANT EXECUTE ON FUNCTION
            public.company_register_org_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_register_scheduler_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_org_replay_checkpoint(TEXT, UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_org_projection(TEXT, UUID, UUID, UUID),
            public.company_rebuild_dri_assignment_projection(UUID, UUID, UUID),
            public.company_rebuild_agent_squad_projection(UUID, UUID, UUID),
            public.company_rebuild_agent_squad_member_projection(UUID, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_dri_assignment_events,
            public.company_agent_squad_events,
            public.company_agent_squad_member_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_dri_assignment(UUID, UUID),
            public.company_replay_agent_squad(UUID, UUID),
            public.company_replay_agent_squad_member(UUID, UUID),
            public.company_dri_assignment_projection_drift(UUID, UUID),
            public.company_agent_squad_projection_drift(UUID, UUID),
            public.company_agent_squad_member_projection_drift(UUID, UUID),
            public.company_current_org_replay_checkpoint(TEXT, UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_org_event_stream_head(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_dri_assignment_events,
            public.company_agent_squad_events,
            public.company_agent_squad_member_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_dri_assignment(UUID, UUID),
            public.company_replay_agent_squad(UUID, UUID),
            public.company_replay_agent_squad_member(UUID, UUID),
            public.company_dri_assignment_projection_drift(UUID, UUID),
            public.company_agent_squad_projection_drift(UUID, UUID),
            public.company_agent_squad_member_projection_drift(UUID, UUID),
            public.company_current_org_replay_checkpoint(TEXT, UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_org_event_stream_head(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_dri_assignment(UUID, UUID) IS
    'Deterministically replays every immutable DRI assignment snapshot, including paperclip_dri_id.';
COMMENT ON FUNCTION public.company_replay_agent_squad(UUID, UUID) IS
    'Deterministically replays every immutable agent-squad snapshot.';
COMMENT ON FUNCTION public.company_replay_agent_squad_member(UUID, UUID) IS
    'Deterministically replays every immutable agent-squad membership snapshot.';
COMMENT ON FUNCTION public.company_rebuild_org_projection(TEXT, UUID, UUID, UUID) IS
    'Admin-only idempotent organization-graph projection repair from canonical replay; canonical event rows remain immutable.';
