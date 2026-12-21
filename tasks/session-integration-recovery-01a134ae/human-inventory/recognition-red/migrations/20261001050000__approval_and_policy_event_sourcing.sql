-- Immutable event streams for three governance authority tables.
--
-- company_approval_requests, company_autonomy_policies and
-- company_llm_gateway_policy decide what agents may do (approvals, kill
-- switches, budgets, concurrency). Until now they were mutable rows with no
-- history: an UPDATE erased the previous decision. This migration keeps the
-- existing writers and readers unchanged and makes each row a replayable
-- projection of an append-only stream, mirroring the per-aggregate idiom of
-- 20260810171000 (context_policy) and 20260810500000 (tool_catalog):
--
--   aggregate kind     event table                       aggregate id
--   approval_request   company_approval_request_events   approval id
--   autonomy_policy    company_autonomy_policy_events    company_id (singleton)
--   gateway_policy     company_gateway_policy_events     company_id (singleton)
--
-- Snapshots hold explicit governance columns only. updated_at is excluded, so
-- writes that only bump updated_at append nothing. Approval created_at,
-- decided_at, expires_at and consumed_at are authority facts and are kept.
-- Timestamps are normalized to UTC text so snapshots do not depend on the
-- session TimeZone. The gateway snapshot includes
-- agent_default_monthly_budget_cents (20261001030500).
--
-- Rows that exist when this runs get one explicit baseline each, actor
-- 'migration:20261001050000'; no earlier history is invented.
--
-- Event actor, first non-empty of:
--   approvals: hsm.approval_event_actor, hsm.event_actor,
--              decided_by (when the transition changes it) / requested_by
--              (baseline), session_user
--   policies:  hsm.policy_event_actor, hsm.event_actor,
--              updated_by (autonomy only), session_user
-- Reason/source revision: hsm.approval_event_reason /
-- hsm.approval_event_source_revision and hsm.policy_event_reason /
-- hsm.policy_event_source_revision. Causation, correlation and idempotency
-- come from hsm.event_* exactly as in every other ledger.
--
-- Generic dispatchers: company_current_replay_checkpoint,
-- company_record_replay_checkpoint, company_rebuild_projection and
-- company_register_event_schema are renamed to *_legacy_v17 / _legacy_v16 and
-- wrapped, so every prior kind and branch is reached unchanged. The
-- tenant-bound head exporter, the replay registry guards and the command
-- envelope mapping get additive CASE entries (the 20260810500000 technique).

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational',
            'task_context', 'goal', 'project', 'agent', 'memory_entry',
            'memory_edge', 'company', 'run', 'task_run_snapshot',
            'run_wait_condition', 'workflow_frame', 'run_fork',
            'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job',
            'runtime_daemon', 'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session',
            'agent_channel_membership', 'connector_account',
            'connector_oauth_state', 'principal_token', 'delegation',
            'tool_catalog', 'approval_request', 'autonomy_policy',
            'gateway_policy'
        ));

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational',
            'task_context', 'goal', 'project', 'agent', 'memory_entry',
            'memory_edge', 'company', 'run', 'task_run_snapshot',
            'run_wait_condition', 'workflow_frame', 'run_fork',
            'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job',
            'runtime_daemon', 'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session',
            'agent_channel_membership', 'task_operational', 'task_context',
            'connector_account', 'connector_oauth_state', 'principal_token',
            'delegation', 'tool_catalog', 'approval_request',
            'autonomy_policy', 'gateway_policy'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational',
            'task_context', 'goal', 'project', 'agent', 'memory_entry',
            'memory_edge', 'company', 'run', 'task_run_snapshot',
            'run_wait_condition', 'workflow_frame', 'run_fork',
            'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job',
            'runtime_daemon', 'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session',
            'agent_channel_membership', 'connector_account',
            'connector_oauth_state', 'principal_token', 'delegation',
            'tool_catalog', 'approval_request', 'autonomy_policy',
            'gateway_policy'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational',
            'task_context', 'goal', 'project', 'agent', 'memory_entry',
            'memory_edge', 'company', 'run', 'task_run_snapshot',
            'run_wait_condition', 'workflow_frame', 'run_fork',
            'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job',
            'runtime_daemon', 'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session',
            'agent_channel_membership', 'connector_account',
            'connector_oauth_state', 'principal_token', 'delegation',
            'tool_catalog', 'approval_request', 'autonomy_policy',
            'gateway_policy'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('approval_request', 'approval_request_baseline.v1', 1,
        'company_replay_approval_request', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('approval_request', 'approval_request_changed.v1', 1,
        'company_replay_approval_request', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('approval_request', 'approval_request_deleted.v1', 1,
        'company_replay_approval_request', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('autonomy_policy', 'autonomy_policy_baseline.v1', 1,
        'company_replay_autonomy_policy', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('autonomy_policy', 'autonomy_policy_changed.v1', 1,
        'company_replay_autonomy_policy', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('autonomy_policy', 'autonomy_policy_deleted.v1', 1,
        'company_replay_autonomy_policy', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('gateway_policy', 'gateway_policy_baseline.v1', 1,
        'company_replay_gateway_policy', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('gateway_policy', 'gateway_policy_changed.v1', 1,
        'company_replay_gateway_policy', 'baseline', NULL, NULL,
        'migration:20261001050000'),
    ('gateway_policy', 'gateway_policy_deleted.v1', 1,
        'company_replay_gateway_policy', 'baseline', NULL, NULL,
        'migration:20261001050000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;


-- to_jsonb(timestamptz) renders in the session TimeZone; normalize to UTC so
-- a writer in one zone and a drift check in another compare equal.
CREATE OR REPLACE FUNCTION public.company_approval_policy_snapshot_utc(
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


-- ===========================================================================
-- approval-request stream (company_approval_requests -> company_approval_request_events)
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_approval_request_snapshot_normalize(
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
        'risk_domain', p_snapshot -> 'risk_domain',
        'risk_level', p_snapshot -> 'risk_level',
        'action_type', p_snapshot -> 'action_type',
        'subject_type', p_snapshot -> 'subject_type',
        'subject_id', p_snapshot -> 'subject_id',
        'request_payload', p_snapshot -> 'request_payload',
        'policy_reason', p_snapshot -> 'policy_reason',
        'status', p_snapshot -> 'status',
        'requested_by', p_snapshot -> 'requested_by',
        'decided_by', p_snapshot -> 'decided_by',
        'decided_at', public.company_approval_policy_snapshot_utc(p_snapshot -> 'decided_at'),
        'expires_at', public.company_approval_policy_snapshot_utc(p_snapshot -> 'expires_at'),
        'created_at', public.company_approval_policy_snapshot_utc(p_snapshot -> 'created_at'),
        'consumed_at', public.company_approval_policy_snapshot_utc(p_snapshot -> 'consumed_at'),
        'consumed_receipt_id', p_snapshot -> 'consumed_receipt_id'
    )
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY['id', 'company_id', 'risk_domain', 'risk_level', 'action_type', 'subject_type', 'subject_id', 'request_payload', 'policy_reason', 'status', 'requested_by', 'decided_by', 'decided_at', 'expires_at', 'created_at', 'consumed_at', 'consumed_receipt_id']
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'risk_domain') = 'string'
       AND jsonb_typeof(p_snapshot -> 'risk_level') = 'string'
       AND jsonb_typeof(p_snapshot -> 'action_type') = 'string'
       AND jsonb_typeof(p_snapshot -> 'subject_type') = 'string'
       AND jsonb_typeof(p_snapshot -> 'subject_id') = 'string'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'policy_reason') IN ('string', 'null'), FALSE)
       AND jsonb_typeof(p_snapshot -> 'status') = 'string'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'requested_by') IN ('string', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'decided_by') IN ('string', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'decided_at') IN ('string', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'expires_at') IN ('string', 'null'), FALSE)
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'consumed_at') IN ('string', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'consumed_receipt_id') IN ('string', 'null'), FALSE)
$$;

CREATE TABLE public.company_approval_request_events (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    approval_request_id UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_type         TEXT NOT NULL,
    schema_version     SMALLINT NOT NULL DEFAULT 1,
    from_snapshot      JSONB,
    snapshot           JSONB,
    actor              TEXT NOT NULL,
    reason             TEXT,
    source_revision    TEXT,
    causation_id       UUID,
    correlation_id     UUID,
    idempotency_key    TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_approval_request_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_approval_request_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_approval_request_events_kind_chk CHECK (event_type IN (
        'approval_request_baseline.v1', 'approval_request_changed.v1', 'approval_request_deleted.v1'
    )),
    CONSTRAINT company_approval_request_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_approval_request_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_approval_request_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_approval_request_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_approval_request_events_shape_chk CHECK (
        (event_type = 'approval_request_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'approval_request_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'approval_request_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_approval_request_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_approval_request_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_approval_request_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_approval_request_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, approval_request_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, approval_request_id, 'id'
        )
    ),
    CONSTRAINT company_approval_request_events_version_uq
        UNIQUE (company_id, approval_request_id, aggregate_version)
);

CREATE INDEX company_approval_request_events_replay_idx
    ON public.company_approval_request_events(company_id, approval_request_id, aggregate_version);
-- Not unique: one request can legitimately write several events here
-- (expire a lapsed approval, then file a new one). The key is provenance.
CREATE INDEX company_approval_request_events_idempotency_idx
    ON public.company_approval_request_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_approval_request_events IS
    'Canonical immutable approval-request snapshots (status, decision, expiry, consumption). company_approval_requests is the replay cache read by approval gates.';

-- Explicit migration boundary: rows that already exist get one baseline each.
-- No pre-history is invented; the actor names this migration.
INSERT INTO public.company_approval_request_events(
    company_id, approval_request_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT projection.company_id,
       projection.id,
       1,
       'approval_request_baseline.v1',
       1,
       NULL,
       public.company_approval_request_snapshot_normalize(to_jsonb(projection)),
       'migration:20261001050000',
       'migration boundary baseline',
       '20261001050000'
  FROM public.company_approval_requests AS projection
 ORDER BY projection.company_id, projection.id;

CREATE OR REPLACE FUNCTION public.company_approval_request_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'approval_request'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported approval-request event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- Company erasure arrives as an FK cascade (trigger depth >= 2), and the
-- parent row can still be visible to child cascade triggers; both signals
-- exempt the cascade (see 20260730090000). Direct DELETE/UPDATE is refused.
CREATE OR REPLACE FUNCTION public.company_approval_request_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_approval_request_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_append_baseline(
    p_company_id UUID, p_aggregate_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('approval_request') THEN
        RETURN;
    END IF;
    normalized := public.company_approval_request_snapshot_normalize(p_snapshot);
    IF NOT public.company_approval_request_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_aggregate_id, 'id'
       ) THEN
        RAISE EXCEPTION 'approval-request baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_approval_request_events AS event
         WHERE event.company_id = p_company_id
           AND event.approval_request_id = p_aggregate_id
    ) THEN
        RAISE EXCEPTION 'approval-request history already exists for %; a deleted aggregate cannot be recreated',
            p_aggregate_id
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_approval_request_events(
        company_id, approval_request_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, 1, 'approval_request_baseline.v1', 1,
        NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.approval_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(normalized ->> 'requested_by', 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.approval_event_reason', true), ''),
        NULLIF(current_setting('hsm.approval_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_append_transition(
    p_company_id UUID,
    p_aggregate_id UUID,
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
    IF public.company_projection_rebuild_authorized('approval_request') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'approval-request transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_from := public.company_approval_request_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_approval_request_snapshot_normalize(p_to_snapshot);
    -- Writes that only touch excluded columns (updated_at) are not events.
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_approval_request_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_aggregate_id, 'id'
       )
       OR (
           normalized_to IS NOT NULL
           AND (
               NOT public.company_approval_request_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_aggregate_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'approval-request transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_approval_request_events AS event
     WHERE event.company_id = p_company_id
       AND event.approval_request_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'approval-request history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'approval_request_deleted.v1' THEN
        RAISE EXCEPTION 'deleted approval-request history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'approval-request projection drift at event version %',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_approval_request_events(
        company_id, approval_request_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL THEN 'approval_request_deleted.v1'
             ELSE 'approval_request_changed.v1' END,
        1, normalized_from, normalized_to,
        COALESCE(
            NULLIF(current_setting('hsm.approval_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(CASE WHEN normalized_to ->> 'decided_by' IS DISTINCT FROM normalized_from ->> 'decided_by'
                 THEN normalized_to ->> 'decided_by' END, 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.approval_event_reason', true), ''),
        NULLIF(current_setting('hsm.approval_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_after_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_approval_request_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('approval_request') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'approval-request aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_approval_request_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_before_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('approval_request') THEN
        RETURN OLD;
    END IF;
    -- Company erasure: the cascade removes the stream too, so no tombstone.
    IF pg_trigger_depth() > 1 OR NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_approval_request_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_approval_request_events_provenance_before_insert
    ON public.company_approval_request_events;
CREATE TRIGGER company_approval_request_events_provenance_before_insert
    BEFORE INSERT ON public.company_approval_request_events
    FOR EACH ROW EXECUTE FUNCTION public.company_approval_request_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_approval_request_events_append_only
    ON public.company_approval_request_events;
CREATE TRIGGER company_approval_request_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_approval_request_events
    FOR EACH ROW EXECUTE FUNCTION public.company_approval_request_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_approval_requests_event_after_insert ON public.company_approval_requests;
CREATE TRIGGER company_approval_requests_event_after_insert
    AFTER INSERT ON public.company_approval_requests
    FOR EACH ROW EXECUTE FUNCTION public.company_approval_request_after_insert();
DROP TRIGGER IF EXISTS company_approval_requests_event_before_update ON public.company_approval_requests;
CREATE TRIGGER company_approval_requests_event_before_update
    BEFORE UPDATE ON public.company_approval_requests
    FOR EACH ROW EXECUTE FUNCTION public.company_approval_request_before_update();
DROP TRIGGER IF EXISTS company_approval_requests_event_before_delete ON public.company_approval_requests;
CREATE TRIGGER company_approval_requests_event_before_delete
    BEFORE DELETE ON public.company_approval_requests
    FOR EACH ROW EXECUTE FUNCTION public.company_approval_request_before_delete();

ALTER TABLE public.company_approval_request_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_approval_request_events;
CREATE POLICY company_isolation ON public.company_approval_request_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_approval_request_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_approval_request(
    p_company_id UUID, p_aggregate_id UUID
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
    PERFORM public.company_replay_registry_assert_history(
        'approval_request', p_company_id, p_aggregate_id
    );
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.schema_version,
               event.from_snapshot, event.snapshot
          FROM public.company_approval_request_events AS event
         WHERE event.company_id = p_company_id
           AND event.approval_request_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_replay_registry_assert_event(
            'approval_request', event_row.event_type, event_row.schema_version
        );
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_approval_request_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'approval-request predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_approval_request_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'approval-request snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_aggregate_id, 'id',
            'approval-request predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_aggregate_id, 'id',
            'approval-request'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'approval-request event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'approval_request_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'approval-request version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'approval-request history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'approval-request predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'approval_request_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'approval_request_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported approval-request event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'approval-request history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_approval_request_projection_drift(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    company_id UUID, aggregate_id UUID, projected_snapshot JSONB,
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
      FROM public.company_replay_approval_request(p_company_id, p_aggregate_id) AS replay;
    SELECT public.company_approval_request_snapshot_normalize(to_jsonb(projection))
      INTO projected_snapshot
      FROM public.company_approval_requests AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_aggregate_id;
    company_id := p_company_id;
    aggregate_id := p_aggregate_id;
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

CREATE OR REPLACE FUNCTION public.company_current_approval_request_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD; replay RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'approval_request'
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_approval_request_events AS event
     WHERE event.company_id = p_company_id
       AND event.approval_request_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    SELECT replay_row.* INTO replay
      FROM public.company_replay_approval_request(p_company_id, p_aggregate_id) AS replay_row;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.snapshot IS DISTINCT FROM checkpoint.snapshot THEN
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

CREATE OR REPLACE FUNCTION public.company_record_approval_request_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording approval-request replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'approval-request checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('approval_request:' || p_aggregate_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'approval_request'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_approval_request(p_company_id, p_aggregate_id) AS replay;
    SELECT event.id INTO source_event_id FROM public.company_approval_request_events AS event
     WHERE event.company_id = p_company_id AND event.approval_request_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint approval-request without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'approval_request', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'approval_request'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.* INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'approval_request'
           AND checkpoint.aggregate_id = p_aggregate_id
           AND checkpoint.aggregate_version = replay_row.aggregate_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
           OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
            RAISE EXCEPTION 'approval-request checkpoint version already belongs to a different replay'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

-- Repair updates the projection row in place (never DELETE+INSERT): other
-- tables reference these rows with ON DELETE RESTRICT / SET NULL foreign keys.
CREATE OR REPLACE FUNCTION public.company_rebuild_approval_request_projection(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    repaired public.company_approval_requests%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'approval-request projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'approval-request projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('approval_request:' || p_aggregate_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_approval_requests AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_aggregate_id
     FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'approval_request'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_approval_request(p_company_id, p_aggregate_id) AS replay;
    SELECT EXISTS (SELECT 1 FROM public.company_approval_requests AS projection WHERE projection.company_id = p_company_id AND projection.id = p_aggregate_id)
      INTO projection_exists;
    SELECT event.id INTO source_event_id FROM public.company_approval_request_events AS event
     WHERE event.company_id = p_company_id AND event.approval_request_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair approval-request without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'approval_request', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_approval_requests
         WHERE company_id = p_company_id AND id = p_aggregate_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.company_approval_requests, replay_row.snapshot);
        IF repaired.id IS DISTINCT FROM p_aggregate_id
           OR repaired.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'approval-request replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.company_approval_requests AS target
               SET
                   risk_domain = repaired.risk_domain,
                   risk_level = repaired.risk_level,
                   action_type = repaired.action_type,
                   subject_type = repaired.subject_type,
                   subject_id = repaired.subject_id,
                   request_payload = repaired.request_payload,
                   policy_reason = repaired.policy_reason,
                   status = repaired.status,
                   requested_by = repaired.requested_by,
                   decided_by = repaired.decided_by,
                   decided_at = repaired.decided_at,
                   expires_at = repaired.expires_at,
                   created_at = repaired.created_at,
                   consumed_at = repaired.consumed_at,
                   consumed_receipt_id = repaired.consumed_receipt_id
             WHERE target.company_id = p_company_id AND target.id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_approval_requests(id, company_id, risk_domain, risk_level, action_type, subject_type, subject_id, request_payload, policy_reason, status, requested_by, decided_by, decided_at, expires_at, created_at, consumed_at, consumed_receipt_id)
            VALUES (repaired.id, repaired.company_id, repaired.risk_domain, repaired.risk_level, repaired.action_type, repaired.subject_type, repaired.subject_id, repaired.request_payload, repaired.policy_reason, repaired.status, repaired.requested_by, repaired.decided_by, repaired.decided_at, repaired.expires_at, repaired.created_at, repaired.consumed_at, repaired.consumed_receipt_id);
        END IF;
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', '', TRUE);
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
        p_company_id, 'approval_request', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'approval_request'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

COMMENT ON FUNCTION public.company_replay_approval_request(UUID, UUID) IS
    'Deterministic replay of the immutable approval-request event stream.';
COMMENT ON FUNCTION public.company_approval_request_projection_drift(UUID, UUID) IS
    'Compares the company_approval_requests projection row with canonical approval-request replay.';
COMMENT ON FUNCTION public.company_rebuild_approval_request_projection(UUID, UUID, UUID) IS
    'Admin-only approval-request projection repair from canonical immutable history.';


-- ===========================================================================
-- autonomy-policy stream (company_autonomy_policies -> company_autonomy_policy_events)
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
STABLE
STRICT
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'company_id', p_snapshot -> 'company_id',
        'autonomy_enabled', p_snapshot -> 'autonomy_enabled',
        'kill_switch', p_snapshot -> 'kill_switch',
        'quiet_hours_start_utc', p_snapshot -> 'quiet_hours_start_utc',
        'quiet_hours_end_utc', p_snapshot -> 'quiet_hours_end_utc',
        'max_concurrent_runs', p_snapshot -> 'max_concurrent_runs',
        'daily_budget_usd', p_snapshot -> 'daily_budget_usd',
        'updated_by', p_snapshot -> 'updated_by'
    )
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY['company_id', 'autonomy_enabled', 'kill_switch', 'quiet_hours_start_utc', 'quiet_hours_end_utc', 'max_concurrent_runs', 'daily_budget_usd', 'updated_by']
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'autonomy_enabled') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'kill_switch') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'quiet_hours_start_utc') = 'number'
       AND jsonb_typeof(p_snapshot -> 'quiet_hours_end_utc') = 'number'
       AND jsonb_typeof(p_snapshot -> 'max_concurrent_runs') = 'number'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'daily_budget_usd') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'updated_by') IN ('string', 'null'), FALSE)
$$;

CREATE TABLE public.company_autonomy_policy_events (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_id       UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_type         TEXT NOT NULL,
    schema_version     SMALLINT NOT NULL DEFAULT 1,
    from_snapshot      JSONB,
    snapshot           JSONB,
    actor              TEXT NOT NULL,
    reason             TEXT,
    source_revision    TEXT,
    causation_id       UUID,
    correlation_id     UUID,
    idempotency_key    TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_autonomy_policy_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_autonomy_policy_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_autonomy_policy_events_kind_chk CHECK (event_type IN (
        'autonomy_policy_baseline.v1', 'autonomy_policy_changed.v1', 'autonomy_policy_deleted.v1'
    )),
    CONSTRAINT company_autonomy_policy_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_autonomy_policy_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_autonomy_policy_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_autonomy_policy_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_autonomy_policy_events_singleton_chk
        CHECK (aggregate_id = company_id),
    CONSTRAINT company_autonomy_policy_events_shape_chk CHECK (
        (event_type = 'autonomy_policy_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'autonomy_policy_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'autonomy_policy_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_autonomy_policy_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_autonomy_policy_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_autonomy_policy_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_autonomy_policy_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, aggregate_id, 'company_id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, aggregate_id, 'company_id'
        )
    ),
    CONSTRAINT company_autonomy_policy_events_version_uq
        UNIQUE (company_id, aggregate_id, aggregate_version)
);

CREATE INDEX company_autonomy_policy_events_replay_idx
    ON public.company_autonomy_policy_events(company_id, aggregate_id, aggregate_version);
-- Not unique: one request can legitimately write several events here
-- (expire a lapsed approval, then file a new one). The key is provenance.
CREATE INDEX company_autonomy_policy_events_idempotency_idx
    ON public.company_autonomy_policy_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_autonomy_policy_events IS
    'Canonical immutable autonomy-policy snapshots (kill switch, quiet hours, concurrency, daily budget). company_autonomy_policies is the replay cache; aggregate_id = company_id.';

-- Explicit migration boundary: rows that already exist get one baseline each.
-- No pre-history is invented; the actor names this migration.
INSERT INTO public.company_autonomy_policy_events(
    company_id, aggregate_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT projection.company_id,
       projection.company_id,
       1,
       'autonomy_policy_baseline.v1',
       1,
       NULL,
       public.company_autonomy_policy_snapshot_normalize(to_jsonb(projection)),
       'migration:20261001050000',
       'migration boundary baseline',
       '20261001050000'
  FROM public.company_autonomy_policies AS projection
 ORDER BY projection.company_id, projection.company_id;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'autonomy_policy'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported autonomy-policy event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- Company erasure arrives as an FK cascade (trigger depth >= 2), and the
-- parent row can still be visible to child cascade triggers; both signals
-- exempt the cascade (see 20260730090000). Direct DELETE/UPDATE is refused.
CREATE OR REPLACE FUNCTION public.company_autonomy_policy_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_autonomy_policy_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_append_baseline(
    p_company_id UUID, p_aggregate_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('autonomy_policy') THEN
        RETURN;
    END IF;
    normalized := public.company_autonomy_policy_snapshot_normalize(p_snapshot);
    IF NOT public.company_autonomy_policy_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_aggregate_id, 'company_id'
       ) THEN
        RAISE EXCEPTION 'autonomy-policy baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_autonomy_policy_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_id = p_aggregate_id
    ) THEN
        RAISE EXCEPTION 'autonomy-policy history already exists for %; a deleted aggregate cannot be recreated',
            p_aggregate_id
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_autonomy_policy_events(
        company_id, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, 1, 'autonomy_policy_baseline.v1', 1,
        NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.policy_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(normalized ->> 'updated_by', 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.policy_event_reason', true), ''),
        NULLIF(current_setting('hsm.policy_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_append_transition(
    p_company_id UUID,
    p_aggregate_id UUID,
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
    IF public.company_projection_rebuild_authorized('autonomy_policy') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'autonomy-policy transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_from := public.company_autonomy_policy_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_autonomy_policy_snapshot_normalize(p_to_snapshot);
    -- Writes that only touch excluded columns (updated_at) are not events.
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_autonomy_policy_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_aggregate_id, 'company_id'
       )
       OR (
           normalized_to IS NOT NULL
           AND (
               NOT public.company_autonomy_policy_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_aggregate_id, 'company_id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'autonomy-policy transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_autonomy_policy_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'autonomy-policy history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'autonomy_policy_deleted.v1' THEN
        RAISE EXCEPTION 'deleted autonomy-policy history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'autonomy-policy projection drift at event version %',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_autonomy_policy_events(
        company_id, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL THEN 'autonomy_policy_deleted.v1'
             ELSE 'autonomy_policy_changed.v1' END,
        1, normalized_from, normalized_to,
        COALESCE(
            NULLIF(current_setting('hsm.policy_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(normalized_to ->> 'updated_by', 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.policy_event_reason', true), ''),
        NULLIF(current_setting('hsm.policy_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_after_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_autonomy_policy_append_baseline(
        NEW.company_id, NEW.company_id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('autonomy_policy') THEN
        RETURN NEW;
    END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'autonomy-policy aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_autonomy_policy_append_transition(
        OLD.company_id, OLD.company_id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_before_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('autonomy_policy') THEN
        RETURN OLD;
    END IF;
    -- Company erasure: the cascade removes the stream too, so no tombstone.
    IF pg_trigger_depth() > 1 OR NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_autonomy_policy_append_transition(
        OLD.company_id, OLD.company_id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_autonomy_policy_events_provenance_before_insert
    ON public.company_autonomy_policy_events;
CREATE TRIGGER company_autonomy_policy_events_provenance_before_insert
    BEFORE INSERT ON public.company_autonomy_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_autonomy_policy_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_autonomy_policy_events_append_only
    ON public.company_autonomy_policy_events;
CREATE TRIGGER company_autonomy_policy_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_autonomy_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_autonomy_policy_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_autonomy_policies_event_after_insert ON public.company_autonomy_policies;
CREATE TRIGGER company_autonomy_policies_event_after_insert
    AFTER INSERT ON public.company_autonomy_policies
    FOR EACH ROW EXECUTE FUNCTION public.company_autonomy_policy_after_insert();
DROP TRIGGER IF EXISTS company_autonomy_policies_event_before_update ON public.company_autonomy_policies;
CREATE TRIGGER company_autonomy_policies_event_before_update
    BEFORE UPDATE ON public.company_autonomy_policies
    FOR EACH ROW EXECUTE FUNCTION public.company_autonomy_policy_before_update();
DROP TRIGGER IF EXISTS company_autonomy_policies_event_before_delete ON public.company_autonomy_policies;
CREATE TRIGGER company_autonomy_policies_event_before_delete
    BEFORE DELETE ON public.company_autonomy_policies
    FOR EACH ROW EXECUTE FUNCTION public.company_autonomy_policy_before_delete();

ALTER TABLE public.company_autonomy_policy_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_autonomy_policy_events;
CREATE POLICY company_isolation ON public.company_autonomy_policy_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_autonomy_policy_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_autonomy_policy(
    p_company_id UUID, p_aggregate_id UUID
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
    PERFORM public.company_replay_registry_assert_history(
        'autonomy_policy', p_company_id, p_aggregate_id
    );
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.schema_version,
               event.from_snapshot, event.snapshot
          FROM public.company_autonomy_policy_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_replay_registry_assert_event(
            'autonomy_policy', event_row.event_type, event_row.schema_version
        );
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_autonomy_policy_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'autonomy-policy predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_autonomy_policy_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'autonomy-policy snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_aggregate_id, 'company_id',
            'autonomy-policy predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_aggregate_id, 'company_id',
            'autonomy-policy'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'autonomy-policy event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'autonomy_policy_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'autonomy-policy version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'autonomy-policy history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'autonomy-policy predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'autonomy_policy_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'autonomy_policy_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported autonomy-policy event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'autonomy-policy history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_autonomy_policy_projection_drift(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    company_id UUID, aggregate_id UUID, projected_snapshot JSONB,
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
      FROM public.company_replay_autonomy_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT public.company_autonomy_policy_snapshot_normalize(to_jsonb(projection))
      INTO projected_snapshot
      FROM public.company_autonomy_policies AS projection
     WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id;
    company_id := p_company_id;
    aggregate_id := p_aggregate_id;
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

CREATE OR REPLACE FUNCTION public.company_current_autonomy_policy_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD; replay RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'autonomy_policy'
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_autonomy_policy_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    SELECT replay_row.* INTO replay
      FROM public.company_replay_autonomy_policy(p_company_id, p_aggregate_id) AS replay_row;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.snapshot IS DISTINCT FROM checkpoint.snapshot THEN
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

CREATE OR REPLACE FUNCTION public.company_record_autonomy_policy_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording autonomy-policy replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'autonomy-policy checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('autonomy_policy:' || p_aggregate_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'autonomy_policy'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_autonomy_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT event.id INTO source_event_id FROM public.company_autonomy_policy_events AS event
     WHERE event.company_id = p_company_id AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint autonomy-policy without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'autonomy_policy', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'autonomy_policy'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.* INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'autonomy_policy'
           AND checkpoint.aggregate_id = p_aggregate_id
           AND checkpoint.aggregate_version = replay_row.aggregate_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
           OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
            RAISE EXCEPTION 'autonomy-policy checkpoint version already belongs to a different replay'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

-- Repair updates the projection row in place (never DELETE+INSERT): other
-- tables reference these rows with ON DELETE RESTRICT / SET NULL foreign keys.
CREATE OR REPLACE FUNCTION public.company_rebuild_autonomy_policy_projection(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    repaired public.company_autonomy_policies%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'autonomy-policy projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'autonomy-policy projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('autonomy_policy:' || p_aggregate_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_autonomy_policies AS projection
     WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id
     FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'autonomy_policy'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_autonomy_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT EXISTS (SELECT 1 FROM public.company_autonomy_policies AS projection WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id)
      INTO projection_exists;
    SELECT event.id INTO source_event_id FROM public.company_autonomy_policy_events AS event
     WHERE event.company_id = p_company_id AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair autonomy-policy without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'autonomy_policy', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_autonomy_policies
         WHERE company_id = p_company_id AND company_id = p_aggregate_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.company_autonomy_policies, replay_row.snapshot);
        IF repaired.company_id IS DISTINCT FROM p_company_id
           OR repaired.company_id IS DISTINCT FROM p_aggregate_id THEN
            RAISE EXCEPTION 'autonomy-policy replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.company_autonomy_policies AS target
               SET
                   autonomy_enabled = repaired.autonomy_enabled,
                   kill_switch = repaired.kill_switch,
                   quiet_hours_start_utc = repaired.quiet_hours_start_utc,
                   quiet_hours_end_utc = repaired.quiet_hours_end_utc,
                   max_concurrent_runs = repaired.max_concurrent_runs,
                   daily_budget_usd = repaired.daily_budget_usd,
                   updated_by = repaired.updated_by
             WHERE target.company_id = p_company_id AND target.company_id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_autonomy_policies(company_id, autonomy_enabled, kill_switch, quiet_hours_start_utc, quiet_hours_end_utc, max_concurrent_runs, daily_budget_usd, updated_by)
            VALUES (repaired.company_id, repaired.autonomy_enabled, repaired.kill_switch, repaired.quiet_hours_start_utc, repaired.quiet_hours_end_utc, repaired.max_concurrent_runs, repaired.daily_budget_usd, repaired.updated_by);
        END IF;
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', '', TRUE);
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
        p_company_id, 'autonomy_policy', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'autonomy_policy'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

COMMENT ON FUNCTION public.company_replay_autonomy_policy(UUID, UUID) IS
    'Deterministic replay of the immutable autonomy-policy event stream.';
COMMENT ON FUNCTION public.company_autonomy_policy_projection_drift(UUID, UUID) IS
    'Compares the company_autonomy_policies projection row with canonical autonomy-policy replay.';
COMMENT ON FUNCTION public.company_rebuild_autonomy_policy_projection(UUID, UUID, UUID) IS
    'Admin-only autonomy-policy projection repair from canonical immutable history.';


-- ===========================================================================
-- gateway-policy stream (company_llm_gateway_policy -> company_gateway_policy_events)
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_gateway_policy_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
STABLE
STRICT
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'company_id', p_snapshot -> 'company_id',
        'openrouter_key_mode', p_snapshot -> 'openrouter_key_mode',
        'llm_kill_switch', p_snapshot -> 'llm_kill_switch',
        'daily_spend_cap_usd', p_snapshot -> 'daily_spend_cap_usd',
        'monthly_spend_cap_usd', p_snapshot -> 'monthly_spend_cap_usd',
        'max_concurrent_runs', p_snapshot -> 'max_concurrent_runs',
        'max_thread_turns', p_snapshot -> 'max_thread_turns',
        'max_completion_tokens_per_run', p_snapshot -> 'max_completion_tokens_per_run',
        'agent_default_monthly_budget_cents', p_snapshot -> 'agent_default_monthly_budget_cents'
    )
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY['company_id', 'openrouter_key_mode', 'llm_kill_switch', 'daily_spend_cap_usd', 'monthly_spend_cap_usd', 'max_concurrent_runs', 'max_thread_turns', 'max_completion_tokens_per_run', 'agent_default_monthly_budget_cents']
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'openrouter_key_mode') = 'string'
       AND jsonb_typeof(p_snapshot -> 'llm_kill_switch') = 'boolean'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'daily_spend_cap_usd') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'monthly_spend_cap_usd') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'max_concurrent_runs') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'max_thread_turns') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'max_completion_tokens_per_run') IN ('number', 'null'), FALSE)
       AND COALESCE(jsonb_typeof(p_snapshot -> 'agent_default_monthly_budget_cents') IN ('number', 'null'), FALSE)
$$;

CREATE TABLE public.company_gateway_policy_events (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_id       UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_type         TEXT NOT NULL,
    schema_version     SMALLINT NOT NULL DEFAULT 1,
    from_snapshot      JSONB,
    snapshot           JSONB,
    actor              TEXT NOT NULL,
    reason             TEXT,
    source_revision    TEXT,
    causation_id       UUID,
    correlation_id     UUID,
    idempotency_key    TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_gateway_policy_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_gateway_policy_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_gateway_policy_events_kind_chk CHECK (event_type IN (
        'gateway_policy_baseline.v1', 'gateway_policy_changed.v1', 'gateway_policy_deleted.v1'
    )),
    CONSTRAINT company_gateway_policy_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_gateway_policy_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_gateway_policy_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_gateway_policy_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_gateway_policy_events_singleton_chk
        CHECK (aggregate_id = company_id),
    CONSTRAINT company_gateway_policy_events_shape_chk CHECK (
        (event_type = 'gateway_policy_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'gateway_policy_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'gateway_policy_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_gateway_policy_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_gateway_policy_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_gateway_policy_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_gateway_policy_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, aggregate_id, 'company_id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, aggregate_id, 'company_id'
        )
    ),
    CONSTRAINT company_gateway_policy_events_version_uq
        UNIQUE (company_id, aggregate_id, aggregate_version)
);

CREATE INDEX company_gateway_policy_events_replay_idx
    ON public.company_gateway_policy_events(company_id, aggregate_id, aggregate_version);
-- Not unique: one request can legitimately write several events here
-- (expire a lapsed approval, then file a new one). The key is provenance.
CREATE INDEX company_gateway_policy_events_idempotency_idx
    ON public.company_gateway_policy_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_gateway_policy_events IS
    'Canonical immutable LLM-gateway policy snapshots (key mode, kill switch, spend caps, run/turn/token limits, agent default budget). company_llm_gateway_policy is the replay cache; aggregate_id = company_id.';

-- Explicit migration boundary: rows that already exist get one baseline each.
-- No pre-history is invented; the actor names this migration.
INSERT INTO public.company_gateway_policy_events(
    company_id, aggregate_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT projection.company_id,
       projection.company_id,
       1,
       'gateway_policy_baseline.v1',
       1,
       NULL,
       public.company_gateway_policy_snapshot_normalize(to_jsonb(projection)),
       'migration:20261001050000',
       'migration boundary baseline',
       '20261001050000'
  FROM public.company_llm_gateway_policy AS projection
 ORDER BY projection.company_id, projection.company_id;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'gateway_policy'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported gateway-policy event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- Company erasure arrives as an FK cascade (trigger depth >= 2), and the
-- parent row can still be visible to child cascade triggers; both signals
-- exempt the cascade (see 20260730090000). Direct DELETE/UPDATE is refused.
CREATE OR REPLACE FUNCTION public.company_gateway_policy_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_gateway_policy_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_append_baseline(
    p_company_id UUID, p_aggregate_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('gateway_policy') THEN
        RETURN;
    END IF;
    normalized := public.company_gateway_policy_snapshot_normalize(p_snapshot);
    IF NOT public.company_gateway_policy_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_aggregate_id, 'company_id'
       ) THEN
        RAISE EXCEPTION 'gateway-policy baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_gateway_policy_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_id = p_aggregate_id
    ) THEN
        RAISE EXCEPTION 'gateway-policy history already exists for %; a deleted aggregate cannot be recreated',
            p_aggregate_id
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_gateway_policy_events(
        company_id, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, 1, 'gateway_policy_baseline.v1', 1,
        NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.policy_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(NULL::TEXT, 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.policy_event_reason', true), ''),
        NULLIF(current_setting('hsm.policy_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_append_transition(
    p_company_id UUID,
    p_aggregate_id UUID,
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
    IF public.company_projection_rebuild_authorized('gateway_policy') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'gateway-policy transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_from := public.company_gateway_policy_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_gateway_policy_snapshot_normalize(p_to_snapshot);
    -- Writes that only touch excluded columns (updated_at) are not events.
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_gateway_policy_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_aggregate_id, 'company_id'
       )
       OR (
           normalized_to IS NOT NULL
           AND (
               NOT public.company_gateway_policy_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_aggregate_id, 'company_id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'gateway-policy transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_gateway_policy_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'gateway-policy history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'gateway_policy_deleted.v1' THEN
        RAISE EXCEPTION 'deleted gateway-policy history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'gateway-policy projection drift at event version %',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_gateway_policy_events(
        company_id, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_id, previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL THEN 'gateway_policy_deleted.v1'
             ELSE 'gateway_policy_changed.v1' END,
        1, normalized_from, normalized_to,
        COALESCE(
            NULLIF(current_setting('hsm.policy_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            NULLIF(btrim(left(NULL::TEXT, 256)), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.policy_event_reason', true), ''),
        NULLIF(current_setting('hsm.policy_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_after_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_gateway_policy_append_baseline(
        NEW.company_id, NEW.company_id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('gateway_policy') THEN
        RETURN NEW;
    END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'gateway-policy aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_gateway_policy_append_transition(
        OLD.company_id, OLD.company_id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_before_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('gateway_policy') THEN
        RETURN OLD;
    END IF;
    -- Company erasure: the cascade removes the stream too, so no tombstone.
    IF pg_trigger_depth() > 1 OR NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_gateway_policy_append_transition(
        OLD.company_id, OLD.company_id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_gateway_policy_events_provenance_before_insert
    ON public.company_gateway_policy_events;
CREATE TRIGGER company_gateway_policy_events_provenance_before_insert
    BEFORE INSERT ON public.company_gateway_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_gateway_policy_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_gateway_policy_events_append_only
    ON public.company_gateway_policy_events;
CREATE TRIGGER company_gateway_policy_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_gateway_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_gateway_policy_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_llm_gateway_policy_event_after_insert ON public.company_llm_gateway_policy;
CREATE TRIGGER company_llm_gateway_policy_event_after_insert
    AFTER INSERT ON public.company_llm_gateway_policy
    FOR EACH ROW EXECUTE FUNCTION public.company_gateway_policy_after_insert();
DROP TRIGGER IF EXISTS company_llm_gateway_policy_event_before_update ON public.company_llm_gateway_policy;
CREATE TRIGGER company_llm_gateway_policy_event_before_update
    BEFORE UPDATE ON public.company_llm_gateway_policy
    FOR EACH ROW EXECUTE FUNCTION public.company_gateway_policy_before_update();
DROP TRIGGER IF EXISTS company_llm_gateway_policy_event_before_delete ON public.company_llm_gateway_policy;
CREATE TRIGGER company_llm_gateway_policy_event_before_delete
    BEFORE DELETE ON public.company_llm_gateway_policy
    FOR EACH ROW EXECUTE FUNCTION public.company_gateway_policy_before_delete();

ALTER TABLE public.company_gateway_policy_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_gateway_policy_events;
CREATE POLICY company_isolation ON public.company_gateway_policy_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_gateway_policy_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_gateway_policy(
    p_company_id UUID, p_aggregate_id UUID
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
    PERFORM public.company_replay_registry_assert_history(
        'gateway_policy', p_company_id, p_aggregate_id
    );
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.schema_version,
               event.from_snapshot, event.snapshot
          FROM public.company_gateway_policy_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_replay_registry_assert_event(
            'gateway_policy', event_row.event_type, event_row.schema_version
        );
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_gateway_policy_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'gateway-policy predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_gateway_policy_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'gateway-policy snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_aggregate_id, 'company_id',
            'gateway-policy predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_aggregate_id, 'company_id',
            'gateway-policy'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'gateway-policy event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'gateway_policy_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'gateway-policy version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'gateway-policy history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'gateway-policy predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'gateway_policy_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'gateway_policy_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported gateway-policy event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'gateway-policy history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_gateway_policy_projection_drift(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    company_id UUID, aggregate_id UUID, projected_snapshot JSONB,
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
      FROM public.company_replay_gateway_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT public.company_gateway_policy_snapshot_normalize(to_jsonb(projection))
      INTO projected_snapshot
      FROM public.company_llm_gateway_policy AS projection
     WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id;
    company_id := p_company_id;
    aggregate_id := p_aggregate_id;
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

CREATE OR REPLACE FUNCTION public.company_current_gateway_policy_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD; replay RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'gateway_policy'
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_gateway_policy_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    SELECT replay_row.* INTO replay
      FROM public.company_replay_gateway_policy(p_company_id, p_aggregate_id) AS replay_row;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.snapshot IS DISTINCT FROM checkpoint.snapshot THEN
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

CREATE OR REPLACE FUNCTION public.company_record_gateway_policy_replay_checkpoint(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording gateway-policy replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'gateway-policy checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('gateway_policy:' || p_aggregate_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'gateway_policy'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_gateway_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT event.id INTO source_event_id FROM public.company_gateway_policy_events AS event
     WHERE event.company_id = p_company_id AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint gateway-policy without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'gateway_policy', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'gateway_policy'
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.* INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'gateway_policy'
           AND checkpoint.aggregate_id = p_aggregate_id
           AND checkpoint.aggregate_version = replay_row.aggregate_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
           OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
            RAISE EXCEPTION 'gateway-policy checkpoint version already belongs to a different replay'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

-- Repair updates the projection row in place (never DELETE+INSERT): other
-- tables reference these rows with ON DELETE RESTRICT / SET NULL foreign keys.
CREATE OR REPLACE FUNCTION public.company_rebuild_gateway_policy_projection(
    p_company_id UUID, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    repaired public.company_llm_gateway_policy%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'gateway-policy projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'gateway-policy projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('gateway_policy:' || p_aggregate_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_llm_gateway_policy AS projection
     WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id
     FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'gateway_policy'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_gateway_policy(p_company_id, p_aggregate_id) AS replay;
    SELECT EXISTS (SELECT 1 FROM public.company_llm_gateway_policy AS projection WHERE projection.company_id = p_company_id AND projection.company_id = p_aggregate_id)
      INTO projection_exists;
    SELECT event.id INTO source_event_id FROM public.company_gateway_policy_events AS event
     WHERE event.company_id = p_company_id AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair gateway-policy without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'gateway_policy', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_llm_gateway_policy
         WHERE company_id = p_company_id AND company_id = p_aggregate_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.company_llm_gateway_policy, replay_row.snapshot);
        IF repaired.company_id IS DISTINCT FROM p_company_id
           OR repaired.company_id IS DISTINCT FROM p_aggregate_id THEN
            RAISE EXCEPTION 'gateway-policy replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.company_llm_gateway_policy AS target
               SET
                   openrouter_key_mode = repaired.openrouter_key_mode,
                   llm_kill_switch = repaired.llm_kill_switch,
                   daily_spend_cap_usd = repaired.daily_spend_cap_usd,
                   monthly_spend_cap_usd = repaired.monthly_spend_cap_usd,
                   max_concurrent_runs = repaired.max_concurrent_runs,
                   max_thread_turns = repaired.max_thread_turns,
                   max_completion_tokens_per_run = repaired.max_completion_tokens_per_run,
                   agent_default_monthly_budget_cents = repaired.agent_default_monthly_budget_cents
             WHERE target.company_id = p_company_id AND target.company_id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_llm_gateway_policy(company_id, openrouter_key_mode, llm_kill_switch, daily_spend_cap_usd, monthly_spend_cap_usd, max_concurrent_runs, max_thread_turns, max_completion_tokens_per_run, agent_default_monthly_budget_cents)
            VALUES (repaired.company_id, repaired.openrouter_key_mode, repaired.llm_kill_switch, repaired.daily_spend_cap_usd, repaired.monthly_spend_cap_usd, repaired.max_concurrent_runs, repaired.max_thread_turns, repaired.max_completion_tokens_per_run, repaired.agent_default_monthly_budget_cents);
        END IF;
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', '', TRUE);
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
        p_company_id, 'gateway_policy', p_aggregate_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'gateway_policy'
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

COMMENT ON FUNCTION public.company_replay_gateway_policy(UUID, UUID) IS
    'Deterministic replay of the immutable gateway-policy event stream.';
COMMENT ON FUNCTION public.company_gateway_policy_projection_drift(UUID, UUID) IS
    'Compares the company_llm_gateway_policy projection row with canonical gateway-policy replay.';
COMMENT ON FUNCTION public.company_rebuild_gateway_policy_projection(UUID, UUID, UUID) IS
    'Admin-only gateway-policy projection repair from canonical immutable history.';


-- ===========================================================================
-- Schema registration for the three kinds (mirrors
-- company_register_context_policy_event_schema).
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_register_approval_policy_event_schema(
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
    IF p_aggregate_kind IS NULL
       OR p_aggregate_kind NOT IN ('approval_request', 'autonomy_policy', 'gateway_policy') THEN
        RAISE EXCEPTION 'unsupported approval/policy schema aggregate kind %', p_aggregate_kind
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
        RAISE EXCEPTION '% schema identity or compatibility is invalid', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION '% schema identity is already bound to different evidence', p_aggregate_kind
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
            RAISE EXCEPTION '% schema version 1 must be a baseline', p_aggregate_kind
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
                WHERE predecessor.aggregate_kind = p_aggregate_kind
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION '% schema predecessor or upcaster is invalid', p_aggregate_kind
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind, 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

-- ===========================================================================
-- Additive edits to closed-world mappings (20260810500000 technique). Each
-- edit inserts the three kinds before the tool_catalog entry, refuses to run
-- if that anchor is not unique, and is skipped when already applied.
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
                'company_replay_approval_request',
                $marker$('tool_catalog', 'company_replay_tool_catalog'),$marker$,
                $insertion$('approval_request', 'company_replay_approval_request'),
              ('autonomy_policy', 'company_replay_autonomy_policy'),
              ('gateway_policy', 'company_replay_gateway_policy'),
              $insertion$
            ),
            (
                'public.company_replay_registry_assert_history(text,uuid,uuid)',
                'company_approval_request_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'approval_request' THEN
                event_table := 'company_approval_request_events';
                aggregate_column := 'approval_request_id';
            WHEN 'autonomy_policy' THEN
                event_table := 'company_autonomy_policy_events';
                aggregate_column := 'aggregate_id';
            WHEN 'gateway_policy' THEN
                event_table := 'company_gateway_policy_events';
                aggregate_column := 'aggregate_id';
            $insertion$
            ),
            (
                -- The public exporter asserts the signed tenant and reaches
                -- this closed mapping through the v17 compatibility chain.
                'public.company_export_event_stream_head_unbound_v17(uuid,text,uuid)',
                'company_approval_request_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'approval_request' THEN
            event_table := 'company_approval_request_events';
            aggregate_column := 'approval_request_id';
        WHEN 'autonomy_policy' THEN
            event_table := 'company_autonomy_policy_events';
            aggregate_column := 'aggregate_id';
        WHEN 'gateway_policy' THEN
            event_table := 'company_gateway_policy_events';
            aggregate_column := 'aggregate_id';
        $insertion$
            ),
            (
                'public.company_event_command_aggregate_kind(text)',
                'company_approval_request_events',
                $marker$WHEN 'company_tool_catalog_events' THEN 'tool_catalog'$marker$,
                $insertion$WHEN 'company_approval_request_events' THEN 'approval_request'
        WHEN 'company_autonomy_policy_events' THEN 'autonomy_policy'
        WHEN 'company_gateway_policy_events' THEN 'gateway_policy'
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

-- Cross-ledger command envelopes bind these ledgers like every other one.
DROP TRIGGER IF EXISTS company_event_command_after_insert
    ON public.company_approval_request_events;
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_approval_request_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();
DROP TRIGGER IF EXISTS company_event_command_after_insert
    ON public.company_autonomy_policy_events;
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_autonomy_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();
DROP TRIGGER IF EXISTS company_event_command_after_insert
    ON public.company_gateway_policy_events;
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_gateway_policy_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();

-- ===========================================================================
-- Generic dispatchers: rename the current wrapper and route the new kinds
-- first. Everything else falls through to the renamed function unchanged.
-- ===========================================================================

ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v17;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v17;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v17;
ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy_v16;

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
    IF p_aggregate_kind = 'approval_request' THEN
        RETURN QUERY SELECT typed.checkpoint_id, typed.snapshot,
               typed.aggregate_version, typed.deleted, typed.source_event_id
          FROM public.company_current_approval_request_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS typed;
        RETURN;
    ELSIF p_aggregate_kind = 'autonomy_policy' THEN
        RETURN QUERY SELECT typed.checkpoint_id, typed.snapshot,
               typed.aggregate_version, typed.deleted, typed.source_event_id
          FROM public.company_current_autonomy_policy_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS typed;
        RETURN;
    ELSIF p_aggregate_kind = 'gateway_policy' THEN
        RETURN QUERY SELECT typed.checkpoint_id, typed.snapshot,
               typed.aggregate_version, typed.deleted, typed.source_event_id
          FROM public.company_current_gateway_policy_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS typed;
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v17(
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
    IF p_aggregate_kind = 'approval_request' THEN
        RETURN public.company_record_approval_request_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'autonomy_policy' THEN
        RETURN public.company_record_autonomy_policy_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'gateway_policy' THEN
        RETURN public.company_record_gateway_policy_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v17(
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
    IF p_aggregate_kind = 'approval_request' THEN
        RETURN public.company_rebuild_approval_request_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'autonomy_policy' THEN
        RETURN public.company_rebuild_autonomy_policy_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'gateway_policy' THEN
        RETURN public.company_rebuild_gateway_policy_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v17(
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
    IF p_aggregate_kind IN ('approval_request', 'autonomy_policy', 'gateway_policy') THEN
        RETURN public.company_register_approval_policy_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v16(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

-- ===========================================================================
-- Privileges. Every new function starts private; role DDL is conditional.
-- ===========================================================================

DO $$
DECLARE
    kind TEXT;
    signature TEXT;
BEGIN
    FOREACH kind IN ARRAY ARRAY['approval_request', 'autonomy_policy', 'gateway_policy'] LOOP
        FOREACH signature IN ARRAY ARRAY[
            format('public.company_%s_snapshot_normalize(JSONB)', kind),
            format('public.company_%s_snapshot_is_valid(JSONB)', kind),
            format('public.company_%s_event_provenance_before_insert()', kind),
            format('public.company_%s_events_forbid_mutation()', kind),
            format('public.company_%s_append_baseline(UUID, UUID, JSONB)', kind),
            format('public.company_%s_append_transition(UUID, UUID, JSONB, JSONB)', kind),
            format('public.company_%s_after_insert()', kind),
            format('public.company_%s_before_update()', kind),
            format('public.company_%s_before_delete()', kind),
            format('public.company_replay_%s(UUID, UUID)', kind),
            format('public.company_%s_projection_drift(UUID, UUID)', kind),
            format('public.company_current_%s_replay_checkpoint(UUID, UUID)', kind),
            format('public.company_record_%s_replay_checkpoint(UUID, UUID, UUID)', kind),
            format('public.company_rebuild_%s_projection(UUID, UUID, UUID)', kind)
        ] LOOP
            EXECUTE format('REVOKE ALL ON FUNCTION %s FROM PUBLIC', signature);
        END LOOP;
    END LOOP;
END
$$;
REVOKE ALL ON FUNCTION public.company_approval_policy_snapshot_utc(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_approval_policy_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
DECLARE
    kind TEXT;
    role_name TEXT;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        FOREACH kind IN ARRAY ARRAY['approval_request', 'autonomy_policy', 'gateway_policy'] LOOP
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_record_%1$s_replay_checkpoint(UUID, UUID, UUID), '
                'public.company_rebuild_%1$s_projection(UUID, UUID, UUID) TO hsm_admin',
                kind
            );
        END LOOP;
        GRANT EXECUTE ON FUNCTION
            public.company_register_approval_policy_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    FOREACH role_name IN ARRAY ARRAY['hsm_company_readonly', 'hsm_company_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT SELECT ON public.company_approval_request_events, '
                'public.company_autonomy_policy_events, '
                'public.company_gateway_policy_events TO %I',
                role_name
            );
            FOREACH kind IN ARRAY ARRAY['approval_request', 'autonomy_policy', 'gateway_policy'] LOOP
                EXECUTE format(
                    'GRANT EXECUTE ON FUNCTION public.company_%1$s_snapshot_normalize(JSONB), '
                    'public.company_%1$s_snapshot_is_valid(JSONB), '
                    'public.company_replay_%1$s(UUID, UUID), '
                    'public.company_%1$s_projection_drift(UUID, UUID), '
                    'public.company_current_%1$s_replay_checkpoint(UUID, UUID) TO %2$I',
                    kind, role_name
                );
            END LOOP;
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_approval_policy_snapshot_utc(JSONB), '
                'public.company_current_replay_checkpoint(UUID, TEXT, UUID) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;
