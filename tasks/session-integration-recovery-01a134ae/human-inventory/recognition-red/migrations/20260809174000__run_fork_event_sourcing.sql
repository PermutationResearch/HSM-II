-- Run-fork aggregate event sourcing.
--
-- `company_os_run_forks` and `company_os_run_fork_branches` are hot
-- projections used by the Gate/runtime path.  Their complete row snapshots
-- are also appended to immutable ledgers here.  A projection update is
-- therefore a cache refresh with a predecessor check, not the source of
-- truth.  Replaying either ledger is deterministic and privileged repair is
-- the only supported way to restore a drifted cache.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
        'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent', 'active_model'
    ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('run_fork', 'run_fork_baseline.v1', 1,
        'company_replay_run_fork', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork', 'run_fork_changed.v1', 1,
        'company_replay_run_fork', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork', 'run_fork_deleted.v1', 1,
        'company_replay_run_fork', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork_branch', 'run_fork_branch_baseline.v1', 1,
        'company_replay_run_fork_branch', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork_branch', 'run_fork_branch_changed.v1', 1,
        'company_replay_run_fork_branch', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork_branch', 'run_fork_branch_deleted.v1', 1,
        'company_replay_run_fork_branch', 'baseline', NULL, NULL,
        'migration:20260809174000'),
    ('run_fork_branch_execution_intent', 'run_fork_branch_execution_intent_baseline.v1', 1,
        'company_replay_run_fork_branch_execution_intent', 'baseline', NULL, NULL,
        'migration:20260809175000'),
    ('run_fork_branch_execution_intent', 'run_fork_branch_execution_intent_changed.v1', 1,
        'company_replay_run_fork_branch_execution_intent', 'baseline', NULL, NULL,
        'migration:20260809175000'),
    ('run_fork_branch_execution_intent', 'run_fork_branch_execution_intent_deleted.v1', 1,
        'company_replay_run_fork_branch_execution_intent', 'baseline', NULL, NULL,
        'migration:20260809175000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
        'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent', 'active_model'
    ));

-- Keep the already-reviewed compatibility API for the original aggregate
-- kinds, but extend it for the two fork streams without duplicating that
-- large legacy implementation.
ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy;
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
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_decoder_ref TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster_ref TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration_ref TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind NOT IN ('run_fork','run_fork_branch','run_fork_branch_execution_intent','active_model') THEN
        RETURN public.company_register_event_schema_legacy(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version, p_upcaster_ref,
            p_migration_ref);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin')
       OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin' USING ERRCODE='insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type,'') = '' OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref,'') = '' OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref,'') = '' OR char_length(normalized_migration_ref) > 512
       OR normalized_mode IS NULL OR normalized_mode NOT IN ('baseline','compatible','upcast','breaking') THEN
        RAISE EXCEPTION 'event schema identity or compatibility evidence is invalid' USING ERRCODE='check_violation';
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline' OR p_predecessor_schema_version IS NOT NULL OR normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'schema version 1 must be a baseline without predecessor or upcaster' USING ERRCODE='check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline' OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version >= p_schema_version THEN
            RAISE EXCEPTION 'schema versions after v1 require an older predecessor and non-baseline mode' USING ERRCODE='check_violation';
        END IF;
        IF NOT EXISTS (SELECT 1 FROM public.company_event_schema_registry predecessor
            WHERE predecessor.aggregate_kind=p_aggregate_kind
              AND predecessor.schema_version=p_predecessor_schema_version
              AND regexp_replace(predecessor.event_type,E'\\.v[0-9]+$','') = regexp_replace(normalized_event_type,E'\\.v[0-9]+$','')) THEN
            RAISE EXCEPTION 'event schema predecessor is not registered' USING ERRCODE='check_violation';
        END IF;
        IF normalized_mode='upcast' AND normalized_upcaster_ref IS NULL THEN
            RAISE EXCEPTION 'upcast schema versions require an upcaster reference' USING ERRCODE='check_violation';
        END IF;
        IF normalized_mode<>'upcast' AND normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'only upcast schema versions may declare an upcaster reference' USING ERRCODE='check_violation';
        END IF;
    END IF;
    SELECT schema.* INTO existing FROM public.company_event_schema_registry schema
     WHERE schema.aggregate_kind=p_aggregate_kind AND schema.event_type=normalized_event_type
       AND schema.schema_version=p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder_ref
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster_ref
           OR existing.migration_ref IS DISTINCT FROM normalized_migration_ref THEN
            RAISE EXCEPTION 'event schema identity is already bound to different compatibility evidence' USING ERRCODE='check_violation';
        END IF;
        RETURN jsonb_build_object('aggregate_kind',existing.aggregate_kind,'event_type',existing.event_type,
            'schema_version',existing.schema_version,'decoder_ref',existing.decoder_ref,
            'compatibility_mode',existing.compatibility_mode,'predecessor_schema_version',existing.predecessor_schema_version,
            'upcaster_ref',existing.upcaster_ref,'migration_ref',existing.migration_ref,'idempotent',TRUE);
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind,event_type,schema_version,decoder_ref,compatibility_mode,
        predecessor_schema_version,upcaster_ref,migration_ref)
    VALUES(p_aggregate_kind,normalized_event_type,p_schema_version::SMALLINT,normalized_decoder_ref,
        normalized_mode,p_predecessor_schema_version::SMALLINT,normalized_upcaster_ref,normalized_migration_ref);
    RETURN jsonb_build_object('aggregate_kind',p_aggregate_kind,'event_type',normalized_event_type,
        'schema_version',p_schema_version,'decoder_ref',normalized_decoder_ref,
        'compatibility_mode',normalized_mode,'predecessor_schema_version',p_predecessor_schema_version,
        'upcaster_ref',normalized_upcaster_ref,'migration_ref',normalized_migration_ref,'idempotent',FALSE);
END
$$;

ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy;
CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_table TEXT; aggregate_column TEXT; event_row RECORD;
    expected_version BIGINT := 1; event_count BIGINT := 0; aggregate_version BIGINT := 0;
    source_event_id UUID; head_hash TEXT := repeat('0',64); frame JSONB;
BEGIN
    IF p_aggregate_kind NOT IN ('run_fork','run_fork_branch','run_fork_branch_execution_intent','active_model') THEN
        RETURN public.company_export_event_stream_head_legacy(
            p_company_id,p_aggregate_kind,p_aggregate_id);
    END IF;
    IF p_company_id IS NULL OR p_aggregate_id IS NULL THEN
        RAISE EXCEPTION 'event-stream head export requires company_id and aggregate_id' USING ERRCODE='not_null_violation';
    END IF;
    IF p_aggregate_kind='run_fork' THEN
        event_table := 'company_run_fork_events'; aggregate_column := 'fork_id';
    ELSIF p_aggregate_kind='run_fork_branch' THEN
        event_table := 'company_run_fork_branch_events'; aggregate_column := 'branch_id';
    ELSIF p_aggregate_kind='run_fork_branch_execution_intent' THEN
        event_table := 'company_run_fork_branch_execution_intent_events'; aggregate_column := 'intent_id';
    ELSE
        event_table := 'company_active_model_events'; aggregate_column := 'company_id';
    END IF;
    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id,event.aggregate_version AS aggregate_version,to_jsonb(event) AS event_json
           FROM public.%I AS event WHERE event.company_id=$1 AND event.%I=$2 ORDER BY event.aggregate_version',
        event_table, aggregate_column) USING p_company_id,p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'event-stream version gap for %/%: expected %, found %',p_aggregate_kind,p_aggregate_id,expected_version,event_row.aggregate_version USING ERRCODE='check_violation';
        END IF;
        frame:=jsonb_build_array('company_os.event_stream_head.v1',p_aggregate_kind,p_aggregate_id::TEXT,head_hash,event_row.event_json);
        head_hash:=encode(sha256(convert_to(frame::TEXT,'UTF8')),'hex');
        source_event_id:=event_row.event_id; aggregate_version:=event_row.aggregate_version;
        event_count:=event_count+1; expected_version:=expected_version+1;
    END LOOP;
    IF event_count=0 THEN
        RAISE EXCEPTION 'event-stream history not found for %/%',p_aggregate_kind,p_aggregate_id USING ERRCODE='no_data_found';
    END IF;
    RETURN jsonb_build_object('schema','company_os.event_stream_head.v1','company_id',p_company_id,
        'aggregate_kind',p_aggregate_kind,'aggregate_id',p_aggregate_id,'aggregate_version',aggregate_version,
        'event_count',event_count,'source_event_id',source_event_id,'head_hash',head_hash);
END
$$;

CREATE TABLE public.company_run_fork_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    fork_id           UUID NOT NULL,
    aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1 CHECK (schema_version = 1),
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL CHECK (char_length(btrim(actor)) BETWEEN 1 AND 256),
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_run_fork_events_type_chk CHECK (
        event_type IN ('run_fork_baseline.v1','run_fork_changed.v1','run_fork_deleted.v1')
    ),
    CONSTRAINT company_run_fork_events_shape_chk CHECK (
        (event_type = 'run_fork_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'run_fork_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'run_fork_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_run_fork_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
        AND (snapshot IS NULL OR (jsonb_typeof(snapshot) = 'object'
            AND snapshot ? 'id' AND snapshot ? 'company_id'))
    ),
    CONSTRAINT company_run_fork_events_reason_chk CHECK (
        reason IS NULL OR char_length(reason) <= 1024
    ),
    CONSTRAINT company_run_fork_events_source_revision_chk CHECK (
        source_revision IS NULL OR char_length(source_revision) <= 512
    ),
    CONSTRAINT company_run_fork_events_idempotency_chk CHECK (
        idempotency_key IS NULL OR (char_length(btrim(idempotency_key)) BETWEEN 1 AND 512)
    ),
    CONSTRAINT company_run_fork_events_version_uq
        UNIQUE (company_id, fork_id, aggregate_version)
);

CREATE INDEX company_run_fork_events_replay_idx
    ON public.company_run_fork_events(company_id, fork_id, aggregate_version);
CREATE UNIQUE INDEX company_run_fork_events_idempotency_uq
    ON public.company_run_fork_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE TABLE public.company_run_fork_branch_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    branch_id         UUID NOT NULL,
    aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1 CHECK (schema_version = 1),
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL CHECK (char_length(btrim(actor)) BETWEEN 1 AND 256),
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_run_fork_branch_events_type_chk CHECK (
        event_type IN ('run_fork_branch_baseline.v1','run_fork_branch_changed.v1',
                       'run_fork_branch_deleted.v1')
    ),
    CONSTRAINT company_run_fork_branch_events_shape_chk CHECK (
        (event_type = 'run_fork_branch_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'run_fork_branch_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'run_fork_branch_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_run_fork_branch_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
        AND (snapshot IS NULL OR (jsonb_typeof(snapshot) = 'object'
            AND snapshot ? 'id' AND snapshot ? 'company_id'))
    ),
    CONSTRAINT company_run_fork_branch_events_reason_chk CHECK (
        reason IS NULL OR char_length(reason) <= 1024
    ),
    CONSTRAINT company_run_fork_branch_events_source_revision_chk CHECK (
        source_revision IS NULL OR char_length(source_revision) <= 512
    ),
    CONSTRAINT company_run_fork_branch_events_idempotency_chk CHECK (
        idempotency_key IS NULL OR (char_length(btrim(idempotency_key)) BETWEEN 1 AND 512)
    ),
    CONSTRAINT company_run_fork_branch_events_version_uq
        UNIQUE (company_id, branch_id, aggregate_version)
);

CREATE INDEX company_run_fork_branch_events_replay_idx
    ON public.company_run_fork_branch_events(company_id, branch_id, aggregate_version);
CREATE UNIQUE INDEX company_run_fork_branch_events_idempotency_uq
    ON public.company_run_fork_branch_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

-- Existing rows are truthful migration-boundary baselines.  History before
-- this migration is not invented.
INSERT INTO public.company_run_fork_events(
    company_id, fork_id, aggregate_version, event_type, from_snapshot,
    snapshot, actor, reason, source_revision
)
SELECT fork.company_id, fork.id, 1, 'run_fork_baseline.v1', NULL,
       to_jsonb(fork), 'migration:20260809174000',
       'migration boundary baseline', '20260809174000'
  FROM public.company_os_run_forks AS fork
 ORDER BY fork.company_id, fork.id;

INSERT INTO public.company_run_fork_branch_events(
    company_id, branch_id, aggregate_version, event_type, from_snapshot,
    snapshot, actor, reason, source_revision
)
SELECT branch.company_id, branch.id, 1, 'run_fork_branch_baseline.v1', NULL,
       to_jsonb(branch), 'migration:20260809174000',
       'migration boundary baseline', '20260809174000'
  FROM public.company_os_run_fork_branches AS branch
 ORDER BY branch.company_id, branch.id;

CREATE OR REPLACE FUNCTION public.company_run_fork_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
    kind TEXT;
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
    kind := CASE TG_TABLE_NAME
        WHEN 'company_run_fork_events' THEN 'run_fork'
        WHEN 'company_run_fork_branch_events' THEN 'run_fork_branch'
    END;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = kind
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported immutable run-fork event schema: %, %, %',
            kind, NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_run_fork_events_provenance_before_insert
    BEFORE INSERT ON public.company_run_fork_events
    FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_event_provenance_before_insert();
CREATE TRIGGER company_run_fork_branch_events_provenance_before_insert
    BEFORE INSERT ON public.company_run_fork_branch_events
    FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_event_provenance_before_insert();

CREATE OR REPLACE FUNCTION public.company_run_fork_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_run_fork_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_run_fork_events
    FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_events_forbid_mutation();
CREATE TRIGGER company_run_fork_branch_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_run_fork_branch_events
    FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_run_fork_append_transition(
    p_company_id UUID, p_fork_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork') THEN RETURN; END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version, event.snapshot, event.event_type
      INTO previous_event
      FROM public.company_run_fork_events event
     WHERE event.company_id = p_company_id AND event.fork_id = p_fork_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN RAISE EXCEPTION 'run-fork history has no baseline' USING ERRCODE='check_violation'; END IF;
    IF previous_event.event_type = 'run_fork_deleted.v1'
       OR previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'run-fork projection drifted before transition' USING ERRCODE='check_violation';
    END IF;
    INSERT INTO public.company_run_fork_events(
        company_id, fork_id, aggregate_version, event_type, from_snapshot,
        snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_fork_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'run_fork_deleted.v1' ELSE 'run_fork_changed.v1' END,
        p_from_snapshot, p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_branch_append_transition(
    p_company_id UUID, p_branch_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch') THEN RETURN; END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version, event.snapshot, event.event_type
      INTO previous_event
      FROM public.company_run_fork_branch_events event
     WHERE event.company_id = p_company_id AND event.branch_id = p_branch_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN RAISE EXCEPTION 'run-fork branch history has no baseline' USING ERRCODE='check_violation'; END IF;
    IF previous_event.event_type = 'run_fork_branch_deleted.v1'
       OR previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'run-fork branch projection drifted before transition' USING ERRCODE='check_violation';
    END IF;
    INSERT INTO public.company_run_fork_branch_events(
        company_id, branch_id, aggregate_version, event_type, from_snapshot,
        snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_branch_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'run_fork_branch_deleted.v1' ELSE 'run_fork_branch_changed.v1' END,
        p_from_snapshot, p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_baseline_after_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork') THEN RETURN NULL; END IF;
    INSERT INTO public.company_run_fork_events(
        company_id, fork_id, aggregate_version, event_type, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'run_fork_baseline.v1', to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_branch_baseline_after_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch') THEN RETURN NULL; END IF;
    INSERT INTO public.company_run_fork_branch_events(
        company_id, branch_id, aggregate_version, event_type, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'run_fork_branch_baseline.v1', to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_before_update()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.parent_run_id IS DISTINCT FROM OLD.parent_run_id
       OR NEW.fork_point_sequence IS DISTINCT FROM OLD.fork_point_sequence
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'run-fork identity is immutable; append a new fork instead' USING ERRCODE='check_violation';
    END IF;
    PERFORM public.company_run_fork_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_branch_before_update()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.fork_id IS DISTINCT FROM OLD.fork_id
       OR NEW.label IS DISTINCT FROM OLD.label
       OR NEW.workspace_slug IS DISTINCT FROM OLD.workspace_slug
       OR NEW.budget_scope IS DISTINCT FROM OLD.budget_scope
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'run-fork branch identity is immutable; append a new branch instead' USING ERRCODE='check_violation';
    END IF;
    PERFORM public.company_run_fork_branch_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_before_delete()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_run_fork_append_transition(OLD.company_id, OLD.id, to_jsonb(OLD), NULL);
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_branch_before_delete()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_run_fork_branch_append_transition(OLD.company_id, OLD.id, to_jsonb(OLD), NULL);
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_run_fork_baseline_after_insert ON public.company_os_run_forks;
CREATE TRIGGER company_run_fork_baseline_after_insert AFTER INSERT ON public.company_os_run_forks
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_baseline_after_insert();
DROP TRIGGER IF EXISTS company_run_fork_before_update ON public.company_os_run_forks;
CREATE TRIGGER company_run_fork_before_update BEFORE UPDATE ON public.company_os_run_forks
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_before_update();
DROP TRIGGER IF EXISTS company_run_fork_before_delete ON public.company_os_run_forks;
CREATE TRIGGER company_run_fork_before_delete BEFORE DELETE ON public.company_os_run_forks
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_before_delete();
DROP TRIGGER IF EXISTS company_run_fork_branch_baseline_after_insert ON public.company_os_run_fork_branches;
CREATE TRIGGER company_run_fork_branch_baseline_after_insert AFTER INSERT ON public.company_os_run_fork_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_branch_baseline_after_insert();
DROP TRIGGER IF EXISTS company_run_fork_branch_before_update ON public.company_os_run_fork_branches;
CREATE TRIGGER company_run_fork_branch_before_update BEFORE UPDATE ON public.company_os_run_fork_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_branch_before_update();
DROP TRIGGER IF EXISTS company_run_fork_branch_before_delete ON public.company_os_run_fork_branches;
CREATE TRIGGER company_run_fork_branch_before_delete BEFORE DELETE ON public.company_os_run_fork_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_branch_before_delete();

CREATE OR REPLACE FUNCTION public.company_replay_run_fork(
    p_company_id UUID, p_fork_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path = pg_catalog, public AS $$
DECLARE event_row RECORD; expected_version BIGINT := 1; current_snapshot JSONB;
    saw_event BOOLEAN := FALSE; saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN SELECT * FROM public.company_run_fork_events
        WHERE company_id=p_company_id AND fork_id=p_fork_id ORDER BY aggregate_version LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'run-fork event version gap: expected %, found %', expected_version, event_row.aggregate_version USING ERRCODE='check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL AND (event_row.snapshot->>'id' IS DISTINCT FROM p_fork_id::TEXT
            OR event_row.snapshot->>'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION 'run-fork event identity does not match aggregate' USING ERRCODE='check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type <> 'run_fork_baseline.v1' OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'run-fork history must begin with a complete baseline' USING ERRCODE='check_violation';
            END IF;
            current_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone OR event_row.from_snapshot IS DISTINCT FROM current_snapshot THEN
                RAISE EXCEPTION 'run-fork predecessor mismatch at version %', event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
            IF event_row.event_type = 'run_fork_changed.v1' AND event_row.snapshot IS NOT NULL THEN
                current_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'run_fork_deleted.v1' AND event_row.snapshot IS NULL THEN
                current_snapshot := NULL; saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported run-fork event shape at version %', event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'run-fork history not found' USING ERRCODE='no_data_found'; END IF;
    snapshot := current_snapshot; aggregate_version := expected_version - 1; deleted := saw_tombstone; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_run_fork_branch(
    p_company_id UUID, p_branch_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path = pg_catalog, public AS $$
DECLARE event_row RECORD; expected_version BIGINT := 1; current_snapshot JSONB;
    saw_event BOOLEAN := FALSE; saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN SELECT * FROM public.company_run_fork_branch_events
        WHERE company_id=p_company_id AND branch_id=p_branch_id ORDER BY aggregate_version LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'run-fork branch event version gap: expected %, found %', expected_version, event_row.aggregate_version USING ERRCODE='check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL AND (event_row.snapshot->>'id' IS DISTINCT FROM p_branch_id::TEXT
            OR event_row.snapshot->>'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION 'run-fork branch event identity does not match aggregate' USING ERRCODE='check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type <> 'run_fork_branch_baseline.v1' OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'run-fork branch history must begin with a complete baseline' USING ERRCODE='check_violation';
            END IF;
            current_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone OR event_row.from_snapshot IS DISTINCT FROM current_snapshot THEN
                RAISE EXCEPTION 'run-fork branch predecessor mismatch at version %', event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
            IF event_row.event_type = 'run_fork_branch_changed.v1' AND event_row.snapshot IS NOT NULL THEN
                current_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'run_fork_branch_deleted.v1' AND event_row.snapshot IS NULL THEN
                current_snapshot := NULL; saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported run-fork branch event shape at version %', event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'run-fork branch history not found' USING ERRCODE='no_data_found'; END IF;
    snapshot := current_snapshot; aggregate_version := expected_version - 1; deleted := saw_tombstone; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_projection_drift(
    p_company_id UUID
) RETURNS TABLE(aggregate_kind TEXT, aggregate_id UUID, aggregate_version BIGINT,
               drift_kind TEXT)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path = pg_catalog, public AS $$
DECLARE v_id UUID; replay_row RECORD; projection_snapshot JSONB;
BEGIN
    FOR v_id IN SELECT fork.id FROM public.company_os_run_forks fork WHERE fork.company_id=p_company_id ORDER BY fork.id LOOP
        IF NOT EXISTS (SELECT 1 FROM public.company_run_fork_events event
            WHERE event.company_id=p_company_id AND event.fork_id=v_id) THEN
            aggregate_kind:='run_fork'; aggregate_id:=v_id; aggregate_version:=NULL;
            drift_kind:='history_missing'; RETURN NEXT; CONTINUE;
        END IF;
        SELECT * INTO replay_row FROM public.company_replay_run_fork(p_company_id,v_id);
        SELECT to_jsonb(fork) INTO projection_snapshot FROM public.company_os_run_forks fork
         WHERE fork.company_id=p_company_id AND fork.id=v_id;
        aggregate_kind := 'run_fork'; aggregate_id := v_id; aggregate_version := replay_row.aggregate_version;
        drift_kind := CASE WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
            WHEN projection_snapshot IS NULL THEN 'projection_missing'
            WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
            ELSE 'in_sync' END; RETURN NEXT;
    END LOOP;
    FOR v_id IN SELECT branch.id FROM public.company_os_run_fork_branches branch WHERE branch.company_id=p_company_id ORDER BY branch.id LOOP
        IF NOT EXISTS (SELECT 1 FROM public.company_run_fork_branch_events event
            WHERE event.company_id=p_company_id AND event.branch_id=v_id) THEN
            aggregate_kind:='run_fork_branch'; aggregate_id:=v_id; aggregate_version:=NULL;
            drift_kind:='history_missing'; RETURN NEXT; CONTINUE;
        END IF;
        SELECT * INTO replay_row FROM public.company_replay_run_fork_branch(p_company_id,v_id);
        SELECT to_jsonb(branch) INTO projection_snapshot FROM public.company_os_run_fork_branches branch
         WHERE branch.company_id=p_company_id AND branch.id=v_id;
        aggregate_kind := 'run_fork_branch'; aggregate_id := v_id; aggregate_version := replay_row.aggregate_version;
        drift_kind := CASE WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
            WHEN projection_snapshot IS NULL THEN 'projection_missing'
            WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
            ELSE 'in_sync' END; RETURN NEXT;
    END LOOP;
    FOR v_id IN
        SELECT DISTINCT event.fork_id FROM public.company_run_fork_events event
         WHERE event.company_id=p_company_id
           AND NOT EXISTS (SELECT 1 FROM public.company_os_run_forks fork
                            WHERE fork.company_id=event.company_id AND fork.id=event.fork_id)
         ORDER BY event.fork_id
    LOOP
        SELECT * INTO replay_row FROM public.company_replay_run_fork(p_company_id,v_id);
        aggregate_kind:='run_fork'; aggregate_id:=v_id; aggregate_version:=replay_row.aggregate_version;
        drift_kind:=CASE WHEN replay_row.deleted THEN 'deleted_in_sync' ELSE 'projection_missing' END;
        RETURN NEXT;
    END LOOP;
    FOR v_id IN
        SELECT DISTINCT event.branch_id FROM public.company_run_fork_branch_events event
         WHERE event.company_id=p_company_id
           AND NOT EXISTS (SELECT 1 FROM public.company_os_run_fork_branches branch
                            WHERE branch.company_id=event.company_id AND branch.id=event.branch_id)
         ORDER BY event.branch_id
    LOOP
        SELECT * INTO replay_row FROM public.company_replay_run_fork_branch(p_company_id,v_id);
        aggregate_kind:='run_fork_branch'; aggregate_id:=v_id; aggregate_version:=replay_row.aggregate_version;
        drift_kind:=CASE WHEN replay_row.deleted THEN 'deleted_in_sync' ELSE 'projection_missing' END;
        RETURN NEXT;
    END LOOP;
    RETURN;
END
$$;

-- Append-only replay cache and repair receipts cover both fork aggregate kinds.
CREATE TABLE public.company_run_fork_replay_checkpoints (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(), company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind TEXT NOT NULL CHECK (aggregate_kind IN ('run_fork','run_fork_branch','run_fork_branch_execution_intent','active_model')),
    aggregate_id UUID NOT NULL, aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    source_event_id UUID NOT NULL, snapshot JSONB NOT NULL CHECK (jsonb_typeof(snapshot)='object'),
    request_id UUID NOT NULL, created_by TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,aggregate_kind,aggregate_id,aggregate_version),
    UNIQUE(company_id,aggregate_kind,aggregate_id,request_id)
);
CREATE INDEX company_run_fork_replay_checkpoints_latest_idx
    ON public.company_run_fork_replay_checkpoints(company_id,aggregate_kind,aggregate_id,aggregate_version DESC);

CREATE OR REPLACE FUNCTION public.company_run_fork_replay_checkpoint_forward_only()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path = pg_catalog, public AS $$
DECLARE previous_version BIGINT;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtext(NEW.company_id::TEXT), hashtext(NEW.aggregate_kind || ':' || NEW.aggregate_id::TEXT));
    SELECT aggregate_version INTO previous_version FROM public.company_run_fork_replay_checkpoints
     WHERE company_id=NEW.company_id AND aggregate_kind=NEW.aggregate_kind AND aggregate_id=NEW.aggregate_id
     ORDER BY aggregate_version DESC LIMIT 1;
    IF previous_version IS NOT NULL AND NEW.aggregate_version < previous_version THEN
        RAISE EXCEPTION 'run-fork replay checkpoint would move backwards' USING ERRCODE='check_violation';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER company_run_fork_replay_checkpoint_forward_only BEFORE INSERT ON public.company_run_fork_replay_checkpoints
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_replay_checkpoint_forward_only();

CREATE OR REPLACE FUNCTION public.company_run_fork_replay_checkpoint_no_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'run-fork replay checkpoints are append-only' USING ERRCODE='check_violation';
END
$$;
CREATE TRIGGER company_run_fork_replay_checkpoint_append_only
BEFORE UPDATE OR DELETE ON public.company_run_fork_replay_checkpoints
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_replay_checkpoint_no_mutation();

CREATE TABLE public.company_run_fork_projection_repair_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(), company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind TEXT NOT NULL CHECK (aggregate_kind IN ('run_fork','run_fork_branch','run_fork_branch_execution_intent','active_model')),
    aggregate_id UUID NOT NULL, aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    source_event_id UUID NOT NULL, request_id UUID NOT NULL, result JSONB NOT NULL CHECK (jsonb_typeof(result)='object'),
    created_by TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(), UNIQUE(company_id,aggregate_kind,aggregate_id,request_id)
);
CREATE OR REPLACE FUNCTION public.company_run_fork_projection_repair_no_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'run-fork projection repair receipts are append-only' USING ERRCODE='check_violation';
END
$$;
CREATE TRIGGER company_run_fork_projection_repair_append_only
BEFORE UPDATE OR DELETE ON public.company_run_fork_projection_repair_receipts
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_projection_repair_no_mutation();

CREATE OR REPLACE FUNCTION public.company_current_run_fork_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT, source_event_id UUID)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path = pg_catalog, public AS $$
DECLARE checkpoint RECORD; head_version BIGINT; head_event_id UUID; event_table TEXT;
BEGIN
    SELECT * INTO checkpoint FROM public.company_run_fork_replay_checkpoints
     WHERE company_id=p_company_id AND aggregate_kind=p_aggregate_kind AND aggregate_id=p_aggregate_id
     ORDER BY aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    IF p_aggregate_kind='run_fork' THEN
        SELECT aggregate_version,id INTO head_version,head_event_id FROM public.company_run_fork_events
         WHERE company_id=p_company_id AND fork_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind='run_fork_branch' THEN
        SELECT aggregate_version,id INTO head_version,head_event_id FROM public.company_run_fork_branch_events
         WHERE company_id=p_company_id AND branch_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind='run_fork_branch_execution_intent' THEN
        SELECT aggregate_version,id INTO head_version,head_event_id FROM public.company_run_fork_branch_execution_intent_events
         WHERE company_id=p_company_id AND intent_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind='active_model' THEN
        SELECT aggregate_version,id INTO head_version,head_event_id FROM public.company_active_model_events
         WHERE company_id=p_company_id AND aggregate_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSE RAISE EXCEPTION 'unsupported run-fork aggregate kind %', p_aggregate_kind USING ERRCODE='check_violation'; END IF;
    IF checkpoint.aggregate_version IS DISTINCT FROM head_version OR checkpoint.source_event_id IS DISTINCT FROM head_event_id THEN RETURN; END IF;
    checkpoint_id:=checkpoint.id; snapshot:=checkpoint.snapshot; aggregate_version:=checkpoint.aggregate_version; source_event_id:=checkpoint.source_event_id; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_run_fork_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID; snapshot JSONB; version BIGINT;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN
        RAISE EXCEPTION 'recording run-fork replay checkpoints requires hsm_admin' USING ERRCODE='insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN RAISE EXCEPTION 'run-fork checkpoint request_id is required' USING ERRCODE='not_null_violation'; END IF;
    SELECT * INTO existing FROM public.company_run_fork_replay_checkpoints WHERE company_id=p_company_id AND aggregate_kind=p_aggregate_kind AND aggregate_id=p_aggregate_id AND request_id=p_request_id;
    IF FOUND THEN RETURN jsonb_build_object('checkpoint_id',existing.id,'aggregate_version',existing.aggregate_version,'snapshot',existing.snapshot,'idempotent',TRUE); END IF;
    IF p_aggregate_kind='run_fork' THEN SELECT * INTO replay_row FROM public.company_replay_run_fork(p_company_id,p_aggregate_id);
    ELSIF p_aggregate_kind='run_fork_branch' THEN SELECT * INTO replay_row FROM public.company_replay_run_fork_branch(p_company_id,p_aggregate_id);
    ELSIF p_aggregate_kind='run_fork_branch_execution_intent' THEN SELECT * INTO replay_row FROM public.company_replay_run_fork_branch_execution_intent(p_company_id,p_aggregate_id);
    ELSIF p_aggregate_kind='active_model' THEN SELECT * INTO replay_row FROM public.company_replay_active_model(p_company_id);
    ELSE RAISE EXCEPTION 'unsupported run-fork aggregate kind %',p_aggregate_kind USING ERRCODE='check_violation'; END IF;
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN RAISE EXCEPTION 'cannot checkpoint a deleted run-fork aggregate' USING ERRCODE='check_violation'; END IF;
    snapshot:=replay_row.snapshot; version:=replay_row.aggregate_version;
    IF p_aggregate_kind='run_fork' THEN SELECT id INTO source_event_id FROM public.company_run_fork_events WHERE company_id=p_company_id AND fork_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind='run_fork_branch' THEN SELECT id INTO source_event_id FROM public.company_run_fork_branch_events WHERE company_id=p_company_id AND branch_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind='run_fork_branch_execution_intent' THEN SELECT id INTO source_event_id FROM public.company_run_fork_branch_execution_intent_events WHERE company_id=p_company_id AND intent_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1;
    ELSE SELECT id INTO source_event_id FROM public.company_active_model_events WHERE company_id=p_company_id AND aggregate_id=p_aggregate_id ORDER BY aggregate_version DESC LIMIT 1; END IF;
    INSERT INTO public.company_run_fork_replay_checkpoints(company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,snapshot,request_id,created_by)
    VALUES(p_company_id,p_aggregate_kind,p_aggregate_id,version,source_event_id,snapshot,p_request_id,session_user) ON CONFLICT DO NOTHING;
    SELECT * INTO existing FROM public.company_run_fork_replay_checkpoints WHERE company_id=p_company_id AND aggregate_kind=p_aggregate_kind AND aggregate_id=p_aggregate_id AND request_id=p_request_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'run-fork checkpoint request was lost to a conflicting append' USING ERRCODE='check_violation'; END IF;
    RETURN jsonb_build_object('checkpoint_id',existing.id,'aggregate_version',existing.aggregate_version,'snapshot',existing.snapshot,'idempotent',FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_run_fork(
    p_company_id UUID, p_fork_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE existing RECORD; replay_row RECORD; restored public.company_os_run_forks%ROWTYPE; source_event_id UUID; result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN RAISE EXCEPTION 'run-fork projection repair requires hsm_admin' USING ERRCODE='insufficient_privilege'; END IF;
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts WHERE company_id=p_company_id AND aggregate_kind='run_fork' AND aggregate_id=p_fork_id AND request_id=p_request_id;
    IF FOUND THEN RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',TRUE); END IF;
    SELECT * INTO replay_row FROM public.company_replay_run_fork(p_company_id,p_fork_id);
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN RAISE EXCEPTION 'deleted run-fork projection cannot be recreated' USING ERRCODE='check_violation'; END IF;
    SELECT * INTO restored FROM jsonb_populate_record(NULL::public.company_os_run_forks,replay_row.snapshot);
    PERFORM set_config('hsm.projection_rebuild_kind','run_fork',TRUE);
    UPDATE public.company_os_run_forks SET winner_branch_id=restored.winner_branch_id,selection_rationale=restored.selection_rationale,selected_at=restored.selected_at WHERE company_id=p_company_id AND id=p_fork_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'run-fork projection is missing and cannot be recreated safely' USING ERRCODE='check_violation'; END IF;
    SELECT id INTO source_event_id FROM public.company_run_fork_events WHERE company_id=p_company_id AND fork_id=p_fork_id ORDER BY aggregate_version DESC LIMIT 1;
    result:=jsonb_build_object('repaired',TRUE,'aggregate_version',replay_row.aggregate_version,'source_event_id',source_event_id);
    INSERT INTO public.company_run_fork_projection_repair_receipts(company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,result,created_by)
    VALUES(p_company_id,'run_fork',p_fork_id,replay_row.aggregate_version,source_event_id,p_request_id,result,session_user);
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts WHERE company_id=p_company_id AND aggregate_kind='run_fork' AND aggregate_id=p_fork_id AND request_id=p_request_id;
    RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_run_fork_branch(
    p_company_id UUID, p_branch_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE existing RECORD; replay_row RECORD; restored public.company_os_run_fork_branches%ROWTYPE; source_event_id UUID; result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN RAISE EXCEPTION 'run-fork branch projection repair requires hsm_admin' USING ERRCODE='insufficient_privilege'; END IF;
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts WHERE company_id=p_company_id AND aggregate_kind='run_fork_branch' AND aggregate_id=p_branch_id AND request_id=p_request_id;
    IF FOUND THEN RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',TRUE); END IF;
    SELECT * INTO replay_row FROM public.company_replay_run_fork_branch(p_company_id,p_branch_id);
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN RAISE EXCEPTION 'deleted run-fork branch projection cannot be recreated' USING ERRCODE='check_violation'; END IF;
    SELECT * INTO restored FROM jsonb_populate_record(NULL::public.company_os_run_fork_branches,replay_row.snapshot);
    PERFORM set_config('hsm.projection_rebuild_kind','run_fork_branch',TRUE);
    UPDATE public.company_os_run_fork_branches SET branch_run_id=restored.branch_run_id,state=restored.state,settled_at=restored.settled_at WHERE company_id=p_company_id AND id=p_branch_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'run-fork branch projection is missing and cannot be recreated safely' USING ERRCODE='check_violation'; END IF;
    SELECT id INTO source_event_id FROM public.company_run_fork_branch_events WHERE company_id=p_company_id AND branch_id=p_branch_id ORDER BY aggregate_version DESC LIMIT 1;
    result:=jsonb_build_object('repaired',TRUE,'aggregate_version',replay_row.aggregate_version,'source_event_id',source_event_id);
    INSERT INTO public.company_run_fork_projection_repair_receipts(company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,result,created_by)
    VALUES(p_company_id,'run_fork_branch',p_branch_id,replay_row.aggregate_version,source_event_id,p_request_id,result,session_user);
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts WHERE company_id=p_company_id AND aggregate_kind='run_fork_branch' AND aggregate_id=p_branch_id AND request_id=p_request_id;
    RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',FALSE);
END
$$;

ALTER TABLE public.company_run_fork_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_run_fork_branch_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_run_fork_replay_checkpoints ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_run_fork_projection_repair_receipts ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_run_fork_events USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
CREATE POLICY company_isolation ON public.company_run_fork_branch_events USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
CREATE POLICY company_isolation ON public.company_run_fork_replay_checkpoints USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
CREATE POLICY company_isolation ON public.company_run_fork_projection_repair_receipts USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());

REVOKE INSERT, UPDATE, DELETE ON public.company_run_fork_events, public.company_run_fork_branch_events,
    public.company_run_fork_replay_checkpoints, public.company_run_fork_projection_repair_receipts FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_run_fork(UUID,UUID), public.company_replay_run_fork_branch(UUID,UUID),
    public.company_run_fork_projection_drift(UUID), public.company_current_run_fork_replay_checkpoint(UUID,TEXT,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_run_fork_replay_checkpoint(UUID,TEXT,UUID,UUID),
    public.company_rebuild_run_fork(UUID,UUID,UUID), public.company_rebuild_run_fork_branch(UUID,UUID,UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') THEN
        GRANT SELECT ON public.company_run_fork_events, public.company_run_fork_branch_events,
            public.company_run_fork_replay_checkpoints, public.company_run_fork_projection_repair_receipts TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_record_run_fork_replay_checkpoint(UUID,TEXT,UUID,UUID),
            public.company_rebuild_run_fork(UUID,UUID,UUID), public.company_rebuild_run_fork_branch(UUID,UUID,UUID) TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_run_fork_events, public.company_run_fork_branch_events,
            public.company_run_fork_replay_checkpoints, public.company_run_fork_projection_repair_receipts TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_replay_run_fork(UUID,UUID), public.company_replay_run_fork_branch(UUID,UUID),
            public.company_run_fork_projection_drift(UUID), public.company_current_run_fork_replay_checkpoint(UUID,TEXT,UUID) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_run_fork_events, public.company_run_fork_branch_events,
            public.company_run_fork_replay_checkpoints, public.company_run_fork_projection_repair_receipts TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_replay_run_fork(UUID,UUID), public.company_replay_run_fork_branch(UUID,UUID),
            public.company_run_fork_projection_drift(UUID), public.company_current_run_fork_replay_checkpoint(UUID,TEXT,UUID) TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_run_fork_events IS
    'Append-only complete run-fork snapshots; company_os_run_forks is the disposable Gate projection.';
COMMENT ON TABLE public.company_run_fork_branch_events IS
    'Append-only complete run-fork branch snapshots; branch rows are replayable runtime projections.';
