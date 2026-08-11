-- Immutable lifecycle history for governed review annotations.
--
-- Review annotations are inert evidence, not approval authority. The existing
-- annotation row remains the delivery/read projection; this stream records the
-- complete row so drafts, submissions, and delivery evidence can be replayed
-- without inferring state from a mutable cache.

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
            'trigger_subscription', 'review_annotation'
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
            'trigger_subscription', 'review_annotation'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution',
            'automation_job', 'runtime_daemon', 'trigger_subscription',
            'review_annotation'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution',
            'automation_job', 'runtime_daemon', 'trigger_subscription',
            'review_annotation'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('review_annotation', 'review_annotation_baseline.v1', 1,
        'company_replay_review_annotation', 'baseline', NULL, NULL,
        'migration:20260809183000'),
    ('review_annotation', 'review_annotation_changed.v1', 1,
        'company_replay_review_annotation', 'baseline', NULL, NULL,
        'migration:20260809183000'),
    ('review_annotation', 'review_annotation_deleted.v1', 1,
        'company_replay_review_annotation', 'baseline', NULL, NULL,
        'migration:20260809183000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE TABLE public.company_review_annotation_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    annotation_id     UUID NOT NULL,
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
    CONSTRAINT company_review_annotation_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_review_annotation_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_review_annotation_events_kind_chk
        CHECK (event_type IN (
            'review_annotation_baseline.v1',
            'review_annotation_changed.v1',
            'review_annotation_deleted.v1'
        )),
    CONSTRAINT company_review_annotation_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_review_annotation_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_review_annotation_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_review_annotation_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_review_annotation_events_shape_chk
        CHECK (
            (event_type = 'review_annotation_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'review_annotation_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'review_annotation_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_review_annotation_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'id', 'company_id', 'task_id', 'run_id', 'attempt_id',
                    'agent_id', 'bead_id', 'workspace_generation', 'backend',
                    'vcs_commit_id', 'vcs_change_id', 'path', 'file_digest',
                    'start_line', 'start_anchor', 'end_line', 'end_anchor',
                    'body', 'created_at', 'idempotency_key', 'lifecycle_state',
                    'submission_idempotency_key', 'submitted_at', 'principal',
                    'delivery_channel_id', 'delivery_message_id',
                    'delivery_recipient', 'delivery_idempotency_key',
                    'delivered_at', 'file_lease_generation',
                    'file_lease_fence_digest', 'review_artifact_id'
                ]
            ))
            AND
            (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'id', 'company_id', 'task_id', 'run_id', 'attempt_id',
                    'agent_id', 'bead_id', 'workspace_generation', 'backend',
                    'vcs_commit_id', 'vcs_change_id', 'path', 'file_digest',
                    'start_line', 'start_anchor', 'end_line', 'end_anchor',
                    'body', 'created_at', 'idempotency_key', 'lifecycle_state',
                    'submission_idempotency_key', 'submitted_at', 'principal',
                    'delivery_channel_id', 'delivery_message_id',
                    'delivery_recipient', 'delivery_idempotency_key',
                    'delivered_at', 'file_lease_generation',
                    'file_lease_fence_digest', 'review_artifact_id'
                ]
            ))
        ),
    CONSTRAINT company_review_annotation_events_version_uq
        UNIQUE (company_id, annotation_id, aggregate_version)
);

CREATE INDEX company_review_annotation_events_replay_idx
    ON public.company_review_annotation_events(
        company_id, annotation_id, aggregate_version
    );
CREATE UNIQUE INDEX company_review_annotation_events_idempotency_uq
    ON public.company_review_annotation_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_review_annotation_events IS
    'Canonical immutable complete review-annotation row snapshots; annotations remain inert evidence and never become approval authority.';

INSERT INTO public.company_review_annotation_events(
    company_id, annotation_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT annotation.company_id, annotation.id, 1,
       'review_annotation_baseline.v1', 1,
       NULL, to_jsonb(annotation), 'migration:20260809183000',
       'migration boundary baseline', '20260809183000'
  FROM public.company_os_review_annotations AS annotation
 ORDER BY annotation.company_id, annotation.id;

-- Extend the scheduler helper's closed mapping. The helper remains the common
-- replay/checkpoint/export implementation; only this aggregate-specific table
-- and projection are added here.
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
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
END
$$;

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
        WHEN 'automation_job' THEN
            projection_table := 'automation_jobs';
            aggregate_column := 'id';
        WHEN 'runtime_daemon' THEN
            projection_table := 'runtime_daemons';
            aggregate_column := 'id';
        WHEN 'trigger_subscription' THEN
            projection_table := 'company_trigger_subscriptions';
            aggregate_column := 'id';
        WHEN 'review_annotation' THEN
            projection_table := 'company_os_review_annotations';
            aggregate_column := 'id';
        ELSE
            RAISE EXCEPTION 'unsupported scheduler aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
    EXECUTE format(
        'SELECT to_jsonb(projection)
           FROM public.%I AS projection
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
    ELSIF TG_TABLE_NAME = 'company_os_review_annotations'
          AND (new_snapshot ->> 'idempotency_key' IS DISTINCT FROM old_snapshot ->> 'idempotency_key'
               OR new_snapshot ->> 'principal' IS DISTINCT FROM old_snapshot ->> 'principal') THEN
        RAISE EXCEPTION 'review annotation semantic identity is immutable'
            USING ERRCODE = 'check_violation';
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

DROP TRIGGER IF EXISTS company_review_annotation_events_provenance_before_insert
    ON public.company_review_annotation_events;
CREATE TRIGGER company_review_annotation_events_provenance_before_insert
    BEFORE INSERT ON public.company_review_annotation_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_event_provenance_before_insert();

DROP TRIGGER IF EXISTS company_review_annotation_events_append_only
    ON public.company_review_annotation_events;
CREATE TRIGGER company_review_annotation_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_review_annotation_events
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_review_annotations_baseline_after_insert
    ON public.company_os_review_annotations;
CREATE TRIGGER company_review_annotations_baseline_after_insert
    AFTER INSERT ON public.company_os_review_annotations
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_review_annotations_before_update
    ON public.company_os_review_annotations;
CREATE TRIGGER company_review_annotations_before_update
    BEFORE UPDATE ON public.company_os_review_annotations
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_update();
DROP TRIGGER IF EXISTS company_review_annotations_before_delete
    ON public.company_os_review_annotations;
CREATE TRIGGER company_review_annotations_before_delete
    BEFORE DELETE ON public.company_os_review_annotations
    FOR EACH ROW EXECUTE FUNCTION public.company_scheduler_projection_before_delete();

ALTER TABLE public.company_review_annotation_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_review_annotation_events;
CREATE POLICY company_isolation ON public.company_review_annotation_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_replay_review_annotation(
    p_company_id UUID, p_annotation_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_scheduler('review_annotation', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_review_annotation_projection_drift(
    p_company_id UUID, p_annotation_id UUID
) RETURNS TABLE(
    company_id UUID, annotation_id UUID, projected_snapshot JSONB,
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
          'review_annotation', p_company_id, p_annotation_id
      ) AS drift;
    company_id := row_data.company_id;
    annotation_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_review_annotation_projection(
    p_company_id UUID,
    p_annotation_id UUID,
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
    current_snapshot JSONB;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'review annotation projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('review_annotation:' || p_annotation_id::TEXT)
    );

    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'review_annotation'
       AND receipt.aggregate_id = p_annotation_id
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
      FROM public.company_replay_review_annotation(
          p_company_id, p_annotation_id
      ) AS replay;
    SELECT EXISTS (
        SELECT 1 FROM public.company_os_review_annotations AS annotation
         WHERE annotation.company_id = p_company_id
           AND annotation.id = p_annotation_id
    ) INTO projection_exists;

    IF replay_deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted review annotation projection cannot be repaired in place; use tenant erasure workflow'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        PERFORM set_config('hsm.projection_rebuild_kind', 'review_annotation', TRUE);
        IF projection_exists THEN
            SELECT to_jsonb(annotation) INTO current_snapshot
              FROM public.company_os_review_annotations AS annotation
             WHERE annotation.company_id = p_company_id
               AND annotation.id = p_annotation_id;
            IF current_snapshot ->> 'idempotency_key' IS DISTINCT FROM
               replay_snapshot ->> 'idempotency_key'
               OR current_snapshot ->> 'principal' IS DISTINCT FROM
                  replay_snapshot ->> 'principal' THEN
                RAISE EXCEPTION 'review annotation semantic identity drift cannot be repaired'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.company_os_review_annotations AS annotation
               SET task_id = (replay_snapshot ->> 'task_id')::UUID,
                   run_id = (replay_snapshot ->> 'run_id')::UUID,
                   attempt_id = (replay_snapshot ->> 'attempt_id')::UUID,
                   agent_id = replay_snapshot ->> 'agent_id',
                   bead_id = replay_snapshot ->> 'bead_id',
                   workspace_generation = (replay_snapshot ->> 'workspace_generation')::BIGINT,
                   backend = replay_snapshot ->> 'backend',
                   vcs_commit_id = replay_snapshot ->> 'vcs_commit_id',
                   vcs_change_id = replay_snapshot ->> 'vcs_change_id',
                   path = replay_snapshot ->> 'path',
                   file_digest = replay_snapshot ->> 'file_digest',
                   start_line = (replay_snapshot ->> 'start_line')::INT,
                   start_anchor = replay_snapshot ->> 'start_anchor',
                   end_line = (replay_snapshot ->> 'end_line')::INT,
                   end_anchor = replay_snapshot ->> 'end_anchor',
                   body = replay_snapshot ->> 'body',
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                   lifecycle_state = replay_snapshot ->> 'lifecycle_state',
                   submission_idempotency_key = replay_snapshot ->> 'submission_idempotency_key',
                   submitted_at = (replay_snapshot ->> 'submitted_at')::TIMESTAMPTZ,
                   delivery_channel_id = (replay_snapshot ->> 'delivery_channel_id')::UUID,
                   delivery_message_id = (replay_snapshot ->> 'delivery_message_id')::UUID,
                   delivery_recipient = replay_snapshot ->> 'delivery_recipient',
                   delivery_idempotency_key = replay_snapshot ->> 'delivery_idempotency_key',
                   delivered_at = (replay_snapshot ->> 'delivered_at')::TIMESTAMPTZ,
                   file_lease_generation = (replay_snapshot ->> 'file_lease_generation')::BIGINT,
                   file_lease_fence_digest = replay_snapshot ->> 'file_lease_fence_digest',
                   review_artifact_id = (replay_snapshot ->> 'review_artifact_id')::UUID
             WHERE annotation.company_id = p_company_id
               AND annotation.id = p_annotation_id;
        ELSE
            INSERT INTO public.company_os_review_annotations(
                id, company_id, task_id, run_id, attempt_id, agent_id, bead_id,
                workspace_generation, backend, vcs_commit_id, vcs_change_id,
                path, file_digest, start_line, start_anchor, end_line,
                end_anchor, body, created_at, idempotency_key, lifecycle_state,
                submission_idempotency_key, submitted_at, principal,
                delivery_channel_id, delivery_message_id, delivery_recipient,
                delivery_idempotency_key, delivered_at, file_lease_generation,
                file_lease_fence_digest, review_artifact_id
            ) VALUES (
                p_annotation_id, p_company_id,
                (replay_snapshot ->> 'task_id')::UUID,
                (replay_snapshot ->> 'run_id')::UUID,
                (replay_snapshot ->> 'attempt_id')::UUID,
                replay_snapshot ->> 'agent_id', replay_snapshot ->> 'bead_id',
                (replay_snapshot ->> 'workspace_generation')::BIGINT,
                replay_snapshot ->> 'backend', replay_snapshot ->> 'vcs_commit_id',
                replay_snapshot ->> 'vcs_change_id', replay_snapshot ->> 'path',
                replay_snapshot ->> 'file_digest',
                (replay_snapshot ->> 'start_line')::INT,
                replay_snapshot ->> 'start_anchor',
                (replay_snapshot ->> 'end_line')::INT,
                replay_snapshot ->> 'end_anchor', replay_snapshot ->> 'body',
                (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                replay_snapshot ->> 'idempotency_key',
                replay_snapshot ->> 'lifecycle_state',
                replay_snapshot ->> 'submission_idempotency_key',
                (replay_snapshot ->> 'submitted_at')::TIMESTAMPTZ,
                replay_snapshot ->> 'principal',
                (replay_snapshot ->> 'delivery_channel_id')::UUID,
                (replay_snapshot ->> 'delivery_message_id')::UUID,
                replay_snapshot ->> 'delivery_recipient',
                replay_snapshot ->> 'delivery_idempotency_key',
                (replay_snapshot ->> 'delivered_at')::TIMESTAMPTZ,
                (replay_snapshot ->> 'file_lease_generation')::BIGINT,
                replay_snapshot ->> 'file_lease_fence_digest',
                (replay_snapshot ->> 'review_artifact_id')::UUID
            );
        END IF;
    END IF;

    SELECT event.id INTO source_event_id
      FROM public.company_review_annotation_events AS event
     WHERE event.company_id = p_company_id
       AND event.annotation_id = p_annotation_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair review annotation without canonical history'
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
        p_company_id, 'review_annotation', p_annotation_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'review_annotation'
       AND receipt.aggregate_id = p_annotation_id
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

CREATE OR REPLACE FUNCTION public.company_register_review_annotation_event_schema(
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
    IF p_aggregate_kind IS DISTINCT FROM 'review_annotation'
       OR p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = ''
       OR COALESCE(normalized_decoder_ref, '') = ''
       OR COALESCE(normalized_migration_ref, '') = ''
       OR normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'review annotation event schema identity is invalid'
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
    IF p_schema_version = 1
       AND (normalized_mode <> 'baseline'
            OR p_predecessor_schema_version IS NOT NULL
            OR normalized_upcaster_ref IS NOT NULL) THEN
        RAISE EXCEPTION 'schema version 1 must be a baseline without predecessor or upcaster'
            USING ERRCODE = 'check_violation';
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
        'review_annotation'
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
            p_aggregate_kind, p_event_type, p_schema_version,
            p_decoder_ref, p_compatibility_mode,
            p_predecessor_schema_version, p_upcaster_ref, p_migration_ref
        );
    END IF;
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

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation'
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
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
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
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation'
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
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'review_annotation' THEN
        RETURN public.company_rebuild_review_annotation_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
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

REVOKE ALL ON FUNCTION public.company_register_review_annotation_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_review_annotation(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_review_annotation_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_review_annotation_projection(UUID, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_register_review_annotation_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_review_annotation_projection(UUID, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_review_annotation_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_review_annotation(UUID, UUID),
            public.company_review_annotation_projection_drift(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_review_annotation_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_review_annotation(UUID, UUID),
            public.company_review_annotation_projection_drift(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;
