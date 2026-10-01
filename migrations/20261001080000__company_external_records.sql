-- Postgres system of record for company records synced from external sources.
--
-- Obligations, invoices, conversation cases and deals currently live only in
-- the out-of-repo MailOps SQLite. This migration gives them a tenant-owned
-- Postgres home:
--
--   company_external_records         mutable projection, one row per
--                                    (company, kind, source_system, external_ref)
--   company_external_record_events   immutable per-record history
--                                    (aggregate kind 'external_record')
--
-- The source system owns the record and reports a monotonic source_version.
-- The HTTP route (src/company_os/external_records.rs) applies an upsert only
-- when the reported version is newer; replays of an older or equal version are
-- no-ops when their content is identical and conflicts otherwise. Deletion at
-- the source is a tombstone (deleted_at), never a hard delete, so the history
-- and the stored version survive and stale writes stay refused.
--
-- Typed columns (title, status, counterparty, owner, due_at, amount_cents,
-- currency) are extracted from the payload by the route for querying. They are
-- ordinary columns, not generated ones, and are part of the snapshot.
--
-- The event stream mirrors the per-aggregate idiom of 20260810171000
-- (context_policy) with the newer refinements of 20260810500000 and
-- 20261001050000: registry-asserted replay, UTC-normalized timestamps, the
-- trigger-depth company-erasure exemption of 20260730090000, additive edits to
-- the closed-world mappings, and renamed-and-wrapped generic dispatchers.
--
-- Shared aggregate-kind CHECK constraints are rebuilt from their CURRENT
-- definitions (read from pg_constraint) plus 'external_record', so every kind
-- added by any earlier migration, including 20261001050000, is preserved
-- without restating the list here.
--
-- Event actor, first non-empty of hsm.external_record_event_actor,
-- hsm.event_actor, session_user. Reason / source revision come from
-- hsm.external_record_event_reason / hsm.external_record_event_source_revision.
-- Causation, correlation and idempotency come from hsm.event_* as in every
-- other ledger.

-- ===========================================================================
-- Shared aggregate-kind constraints: current kinds + 'external_record'.
-- ===========================================================================

DO $do$
DECLARE
    target RECORD;
    definition TEXT;
    kinds TEXT[];
BEGIN
    FOR target IN
        SELECT * FROM (VALUES
            ('company_event_schema_registry', 'company_event_schema_registry_kind_chk'),
            ('company_event_stream_anchors', 'company_event_stream_anchors_kind_chk'),
            ('company_aggregate_replay_checkpoints', 'company_aggregate_replay_checkpoints_kind_chk'),
            ('company_projection_repair_receipts', 'company_projection_repair_receipts_kind_chk')
        ) AS targets(table_name, constraint_name)
    LOOP
        SELECT pg_get_constraintdef(constraint_row.oid)
          INTO definition
          FROM pg_constraint AS constraint_row
         WHERE constraint_row.conrelid = format('public.%I', target.table_name)::regclass
           AND constraint_row.conname = target.constraint_name;
        IF definition IS NULL THEN
            RAISE EXCEPTION 'aggregate kind constraint %.% is missing',
                target.table_name, target.constraint_name;
        END IF;
        SELECT array_agg(DISTINCT kind_match[1] ORDER BY kind_match[1])
          INTO kinds
          FROM regexp_matches(definition, '''([a-z0-9_]+)''', 'g') AS kind_match;
        IF kinds IS NULL OR cardinality(kinds) < 2 THEN
            RAISE EXCEPTION 'cannot read aggregate kinds from %.%: %',
                target.table_name, target.constraint_name, definition;
        END IF;
        IF NOT ('external_record' = ANY (kinds)) THEN
            kinds := kinds || 'external_record'::TEXT;
        END IF;
        EXECUTE format('ALTER TABLE public.%I DROP CONSTRAINT %I',
            target.table_name, target.constraint_name);
        -- Keep the canonical IN (...) shape, which pg_get_constraintdef
        -- renders as ARRAY['kind'::text, ...], so a later migration can read
        -- the kinds back the same way this one does.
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
    ('external_record', 'external_record_baseline.v1', 1,
        'company_replay_external_record', 'baseline', NULL, NULL,
        'migration:20261001080000'),
    ('external_record', 'external_record_changed.v1', 1,
        'company_replay_external_record', 'baseline', NULL, NULL,
        'migration:20261001080000'),
    ('external_record', 'external_record_deleted.v1', 1,
        'company_replay_external_record', 'baseline', NULL, NULL,
        'migration:20261001080000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- ===========================================================================
-- Projection table.
-- ===========================================================================

CREATE TABLE public.company_external_records (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    source_system   TEXT NOT NULL,
    external_ref    TEXT NOT NULL,
    source_version  BIGINT NOT NULL,
    payload         JSONB NOT NULL,
    title           TEXT,
    status          TEXT,
    counterparty    TEXT,
    owner           TEXT,
    due_at          TIMESTAMPTZ,
    amount_cents    BIGINT,
    currency        TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    deleted_at      TIMESTAMPTZ,
    CONSTRAINT company_external_records_kind_chk
        CHECK (kind IN ('obligation', 'invoice', 'case', 'deal')),
    CONSTRAINT company_external_records_external_ref_chk
        CHECK (char_length(external_ref) BETWEEN 1 AND 200
               AND btrim(external_ref) = external_ref),
    CONSTRAINT company_external_records_source_system_chk
        CHECK (char_length(source_system) BETWEEN 1 AND 64
               AND btrim(source_system) = source_system),
    CONSTRAINT company_external_records_source_version_chk
        CHECK (source_version >= 0),
    -- The route bounds the serialized payload at 64 KiB; jsonb text output
    -- adds separator whitespace, so the database bound is deliberately looser.
    CONSTRAINT company_external_records_payload_chk
        CHECK (jsonb_typeof(payload) = 'object'
               AND octet_length(payload::TEXT) <= 131072),
    CONSTRAINT company_external_records_text_chk
        CHECK ((title IS NULL OR char_length(title) <= 512)
               AND (status IS NULL OR char_length(status) <= 512)
               AND (counterparty IS NULL OR char_length(counterparty) <= 512)
               AND (owner IS NULL OR char_length(owner) <= 512)),
    CONSTRAINT company_external_records_currency_chk
        CHECK (currency IS NULL OR currency ~ '^[A-Z]{3}$'),
    CONSTRAINT company_external_records_identity_uq
        UNIQUE (company_id, kind, source_system, external_ref)
);

CREATE INDEX company_external_records_page_idx
    ON public.company_external_records(company_id, id);
CREATE INDEX company_external_records_due_idx
    ON public.company_external_records(company_id, kind, due_at)
    WHERE deleted_at IS NULL AND due_at IS NOT NULL;
CREATE INDEX company_external_records_status_idx
    ON public.company_external_records(company_id, kind, status)
    WHERE deleted_at IS NULL;

COMMENT ON TABLE public.company_external_records IS
    'Tenant-owned projection of records synced from external systems (MailOps obligations, invoices, cases, deals). Canonical history is company_external_record_events.';

ALTER TABLE public.company_external_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_external_records FORCE ROW LEVEL SECURITY;
CREATE POLICY company_external_records_tenant_isolation
    ON public.company_external_records
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.company_external_records FROM PUBLIC;

-- ===========================================================================
-- Snapshot shape.
-- ===========================================================================

-- Timestamps are normalized to UTC text so a snapshot does not depend on the
-- session TimeZone that produced it.
CREATE OR REPLACE FUNCTION public.company_external_record_snapshot_utc(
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

-- updated_at is excluded: a write that changes nothing else appends nothing.
CREATE OR REPLACE FUNCTION public.company_external_record_snapshot_normalize(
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
        'kind', p_snapshot -> 'kind',
        'source_system', p_snapshot -> 'source_system',
        'external_ref', p_snapshot -> 'external_ref',
        'source_version', p_snapshot -> 'source_version',
        'payload', p_snapshot -> 'payload',
        'title', p_snapshot -> 'title',
        'status', p_snapshot -> 'status',
        'counterparty', p_snapshot -> 'counterparty',
        'owner', p_snapshot -> 'owner',
        'due_at', public.company_external_record_snapshot_utc(p_snapshot -> 'due_at'),
        'amount_cents', p_snapshot -> 'amount_cents',
        'currency', p_snapshot -> 'currency',
        'deleted_at', public.company_external_record_snapshot_utc(p_snapshot -> 'deleted_at'),
        'created_at', public.company_external_record_snapshot_utc(p_snapshot -> 'created_at')
    )
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT COALESCE(
        jsonb_typeof(p_snapshot) = 'object'
        AND p_snapshot ?& ARRAY[
            'id', 'company_id', 'kind', 'source_system', 'external_ref',
            'source_version', 'payload', 'title', 'status', 'counterparty',
            'owner', 'due_at', 'amount_cents', 'currency', 'deleted_at',
            'created_at'
        ]
        AND jsonb_typeof(p_snapshot -> 'id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'kind') = 'string'
        AND (p_snapshot ->> 'kind') IN ('obligation', 'invoice', 'case', 'deal')
        AND jsonb_typeof(p_snapshot -> 'source_system') = 'string'
        AND jsonb_typeof(p_snapshot -> 'external_ref') = 'string'
        AND jsonb_typeof(p_snapshot -> 'source_version') = 'number'
        AND jsonb_typeof(p_snapshot -> 'payload') = 'object'
        AND jsonb_typeof(p_snapshot -> 'title') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'status') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'counterparty') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'owner') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'due_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'amount_cents') IN ('number', 'null')
        AND jsonb_typeof(p_snapshot -> 'currency') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'deleted_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'created_at') = 'string',
        FALSE
    )
$$;

-- ===========================================================================
-- Immutable event stream.
-- ===========================================================================

CREATE TABLE public.company_external_record_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    external_record_id  UUID NOT NULL,
    aggregate_version   BIGINT NOT NULL,
    event_type          TEXT NOT NULL,
    schema_version      SMALLINT NOT NULL DEFAULT 1,
    from_snapshot       JSONB,
    snapshot            JSONB,
    actor               TEXT NOT NULL,
    reason              TEXT,
    source_revision     TEXT,
    causation_id        UUID,
    correlation_id      UUID,
    idempotency_key     TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_external_record_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_external_record_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_external_record_events_kind_chk CHECK (event_type IN (
        'external_record_baseline.v1', 'external_record_changed.v1',
        'external_record_deleted.v1'
    )),
    CONSTRAINT company_external_record_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_external_record_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_external_record_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_external_record_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_external_record_events_shape_chk CHECK (
        (event_type = 'external_record_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'external_record_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'external_record_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_external_record_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_external_record_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_external_record_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_external_record_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, external_record_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, external_record_id, 'id'
        )
    ),
    CONSTRAINT company_external_record_events_version_uq
        UNIQUE (company_id, external_record_id, aggregate_version)
);

CREATE INDEX company_external_record_events_replay_idx
    ON public.company_external_record_events(
        company_id, external_record_id, aggregate_version
    );
CREATE UNIQUE INDEX company_external_record_events_idempotency_uq
    ON public.company_external_record_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_external_record_events IS
    'Canonical immutable external-record snapshots; company_external_records is a replay cache. The table is new, so no pre-migration baseline is needed.';

CREATE OR REPLACE FUNCTION public.company_external_record_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'external_record'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported external-record event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- Company erasure arrives as an FK cascade (trigger depth >= 2), and the
-- parent row can still be visible to child cascade triggers; both signals
-- exempt the cascade (see 20260730090000). Direct DELETE/UPDATE is refused.
CREATE OR REPLACE FUNCTION public.company_external_record_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_external_record_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_events_forbid_truncate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_external_record_events cannot be truncated'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_append_baseline(
    p_company_id UUID, p_external_record_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('external_record') THEN
        RETURN;
    END IF;
    normalized := public.company_external_record_snapshot_normalize(p_snapshot);
    IF NOT public.company_external_record_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_external_record_id, 'id'
       ) THEN
        RAISE EXCEPTION 'external-record baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_external_record_events(
        company_id, external_record_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_external_record_id, 1, 'external_record_baseline.v1', 1,
        NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.external_record_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.external_record_event_reason', true), ''),
        NULLIF(current_setting('hsm.external_record_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_append_transition(
    p_company_id UUID,
    p_external_record_id UUID,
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
    IF public.company_projection_rebuild_authorized('external_record') THEN
        RETURN;
    END IF;
    normalized_from := public.company_external_record_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_external_record_snapshot_normalize(p_to_snapshot);
    IF p_to_snapshot IS NOT NULL
       AND normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_external_record_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_external_record_id, 'id'
       )
       OR (
           p_to_snapshot IS NOT NULL
           AND (
               NOT public.company_external_record_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_external_record_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'external-record transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'external-record history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'external_record_deleted.v1' THEN
        RAISE EXCEPTION 'deleted external-record history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'external-record projection drift at event version %',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_external_record_events(
        company_id, external_record_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_external_record_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'external_record_deleted.v1'
             ELSE 'external_record_changed.v1' END,
        1, normalized_from,
        CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            NULLIF(current_setting('hsm.external_record_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.external_record_event_reason', true), ''),
        NULLIF(current_setting('hsm.external_record_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_after_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_external_record_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('external_record') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.kind IS DISTINCT FROM OLD.kind
       OR NEW.source_system IS DISTINCT FROM OLD.source_system
       OR NEW.external_ref IS DISTINCT FROM OLD.external_ref THEN
        RAISE EXCEPTION 'external-record aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_external_record_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

-- Ordinary deletion at the source is a tombstone UPDATE. A hard DELETE is
-- recorded as a deletion event, except during company erasure.
CREATE OR REPLACE FUNCTION public.company_external_record_before_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('external_record') THEN
        RETURN OLD;
    END IF;
    IF pg_trigger_depth() > 1
       OR NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_external_record_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE TRIGGER company_external_record_events_provenance_before_insert
    BEFORE INSERT ON public.company_external_record_events
    FOR EACH ROW EXECUTE FUNCTION public.company_external_record_event_provenance_before_insert();
CREATE TRIGGER company_external_record_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_external_record_events
    FOR EACH ROW EXECUTE FUNCTION public.company_external_record_events_forbid_mutation();
CREATE TRIGGER company_external_record_events_no_truncate
    BEFORE TRUNCATE ON public.company_external_record_events
    FOR EACH STATEMENT EXECUTE FUNCTION public.company_external_record_events_forbid_truncate();
CREATE TRIGGER company_external_records_after_insert
    AFTER INSERT ON public.company_external_records
    FOR EACH ROW EXECUTE FUNCTION public.company_external_record_after_insert();
CREATE TRIGGER company_external_records_before_update
    BEFORE UPDATE ON public.company_external_records
    FOR EACH ROW EXECUTE FUNCTION public.company_external_record_before_update();
CREATE TRIGGER company_external_records_before_delete
    BEFORE DELETE ON public.company_external_records
    FOR EACH ROW EXECUTE FUNCTION public.company_external_record_before_delete();

ALTER TABLE public.company_external_record_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_external_record_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_external_record_events FROM PUBLIC;

-- ===========================================================================
-- Replay, drift, checkpoints, repair, schema registration.
-- ===========================================================================

CREATE OR REPLACE FUNCTION public.company_replay_external_record(
    p_company_id UUID, p_external_record_id UUID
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
        'external_record', p_company_id, p_external_record_id
    );
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.schema_version,
               event.from_snapshot, event.snapshot
          FROM public.company_external_record_events AS event
         WHERE event.company_id = p_company_id
           AND event.external_record_id = p_external_record_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_replay_registry_assert_event(
            'external_record', event_row.event_type, event_row.schema_version
        );
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_external_record_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'external-record predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_external_record_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'external-record snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_external_record_id, 'id',
            'external-record predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_external_record_id, 'id',
            'external-record'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'external-record event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'external_record_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'external-record version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'external-record history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'external-record predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'external_record_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'external_record_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported external-record event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'external-record history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_external_record_projection_drift(
    p_company_id UUID, p_external_record_id UUID
) RETURNS TABLE(
    company_id UUID, external_record_id UUID, projected_snapshot JSONB,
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
      FROM public.company_replay_external_record(p_company_id, p_external_record_id) AS replay;
    SELECT public.company_external_record_snapshot_normalize(to_jsonb(record))
      INTO projected_snapshot
      FROM public.company_external_records AS record
     WHERE record.company_id = p_company_id AND record.id = p_external_record_id;
    company_id := p_company_id;
    external_record_id := p_external_record_id;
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

CREATE OR REPLACE FUNCTION public.company_current_external_record_replay_checkpoint(
    p_company_id UUID, p_external_record_id UUID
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
       AND candidate.aggregate_kind = 'external_record'
       AND candidate.aggregate_id = p_external_record_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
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

CREATE OR REPLACE FUNCTION public.company_record_external_record_replay_checkpoint(
    p_company_id UUID, p_external_record_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID; locked_row RECORD;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording external-record replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'external-record checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('external_record:' || p_external_record_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_external_records AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_external_record_id
     FOR UPDATE;
    SELECT 1 INTO locked_row FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'external_record'
       AND checkpoint.aggregate_id = p_external_record_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_external_record(p_company_id, p_external_record_id) AS replay;
    SELECT event.id INTO source_event_id FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint external-record without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'external_record', p_external_record_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'external_record'
       AND checkpoint.aggregate_id = p_external_record_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION 'external-record checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

-- Repair updates the projection row in place when it exists; the snapshot
-- does not carry updated_at, so a repaired or re-inserted row gets the repair
-- time.
CREATE OR REPLACE FUNCTION public.company_rebuild_external_record_projection(
    p_company_id UUID, p_external_record_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    repaired public.company_external_records%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'external-record projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'external-record projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('external_record:' || p_external_record_id::TEXT)
    );
    SELECT 1 INTO locked_row FROM public.company_external_records AS projection
     WHERE projection.company_id = p_company_id AND projection.id = p_external_record_id
     FOR UPDATE;
    SELECT 1 INTO locked_row FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'external_record'
       AND receipt.aggregate_id = p_external_record_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_external_record(p_company_id, p_external_record_id) AS replay;
    SELECT EXISTS (SELECT 1 FROM public.company_external_records AS projection
                    WHERE projection.company_id = p_company_id
                      AND projection.id = p_external_record_id)
      INTO projection_exists;
    SELECT event.id INTO source_event_id FROM public.company_external_record_events AS event
     WHERE event.company_id = p_company_id
       AND event.external_record_id = p_external_record_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair external-record without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'external_record', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_external_records
         WHERE company_id = p_company_id AND id = p_external_record_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(
              NULL::public.company_external_records, replay_row.snapshot
          );
        IF repaired.id IS DISTINCT FROM p_external_record_id
           OR repaired.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'external-record replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        repaired.updated_at := clock_timestamp();
        IF projection_exists THEN
            IF EXISTS (
                SELECT 1 FROM public.company_external_records AS target
                 WHERE target.company_id = p_company_id
                   AND target.id = p_external_record_id
                   AND (target.kind IS DISTINCT FROM repaired.kind
                        OR target.source_system IS DISTINCT FROM repaired.source_system
                        OR target.external_ref IS DISTINCT FROM repaired.external_ref)
            ) THEN
                RAISE EXCEPTION 'external-record natural identity mismatch during repair'
                    USING ERRCODE = 'check_violation';
            END IF;
            UPDATE public.company_external_records AS target
               SET source_version = repaired.source_version,
                   payload = repaired.payload,
                   title = repaired.title,
                   status = repaired.status,
                   counterparty = repaired.counterparty,
                   owner = repaired.owner,
                   due_at = repaired.due_at,
                   amount_cents = repaired.amount_cents,
                   currency = repaired.currency,
                   deleted_at = repaired.deleted_at,
                   created_at = repaired.created_at,
                   updated_at = repaired.updated_at
             WHERE target.company_id = p_company_id AND target.id = p_external_record_id;
        ELSE
            INSERT INTO public.company_external_records VALUES (repaired.*);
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
        p_company_id, 'external_record', p_external_record_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'external_record'
       AND receipt.aggregate_id = p_external_record_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_external_record_event_schema(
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
    IF p_aggregate_kind IS DISTINCT FROM 'external_record' THEN
        RAISE EXCEPTION 'unsupported external-record schema aggregate kind %', p_aggregate_kind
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
        RAISE EXCEPTION 'external-record schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = 'external_record'
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'external-record schema identity is already bound to different evidence'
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
            RAISE EXCEPTION 'external-record schema version 1 must be a baseline'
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
                WHERE predecessor.aggregate_kind = 'external_record'
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'external-record schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        'external_record', normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', 'external_record', 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

COMMENT ON FUNCTION public.company_replay_external_record(UUID, UUID) IS
    'Deterministic, registry-asserted replay of one external-record event stream.';
COMMENT ON FUNCTION public.company_external_record_projection_drift(UUID, UUID) IS
    'Compares the company_external_records projection with its replayed history.';
COMMENT ON FUNCTION public.company_rebuild_external_record_projection(UUID, UUID, UUID) IS
    'Admin-only external-record projection repair from canonical immutable history.';

-- ===========================================================================
-- Additive edits to closed-world mappings (20260810500000 / 20261001050000
-- technique). Each edit inserts 'external_record' before the tool_catalog
-- entry, refuses to run if that anchor is not unique, and is skipped when
-- already applied. Edits preserve whatever kinds earlier migrations added.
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
                'company_replay_external_record',
                $marker$('tool_catalog', 'company_replay_tool_catalog'),$marker$,
                $insertion$('external_record', 'company_replay_external_record'),
              $insertion$
            ),
            (
                'public.company_replay_registry_assert_history(text,uuid,uuid)',
                'company_external_record_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'external_record' THEN
                event_table := 'company_external_record_events';
                aggregate_column := 'external_record_id';
            $insertion$
            ),
            (
                -- The public exporter asserts the signed tenant and reaches
                -- this closed mapping through the v17 compatibility chain.
                'public.company_export_event_stream_head_unbound_v17(uuid,text,uuid)',
                'company_external_record_events',
                $marker$WHEN 'tool_catalog' THEN$marker$,
                $insertion$WHEN 'external_record' THEN
            event_table := 'company_external_record_events';
            aggregate_column := 'external_record_id';
        $insertion$
            ),
            (
                'public.company_event_command_aggregate_kind(text)',
                'company_external_record_events',
                $marker$WHEN 'company_tool_catalog_events' THEN 'tool_catalog'$marker$,
                $insertion$WHEN 'company_external_record_events' THEN 'external_record'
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

-- Cross-ledger command envelopes bind this ledger like every other one.
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_external_record_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();

-- The per-company hash-chained journal (20261001060000) covers this ledger.
INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('company_external_record_events', '20261001080000')
ON CONFLICT (table_name) DO NOTHING;
CREATE TRIGGER company_journal_enqueue
    AFTER INSERT ON public.company_external_record_events
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

-- ===========================================================================
-- Generic dispatchers: rename the current wrapper and route the new kind
-- first. Every other kind falls through to the renamed function unchanged,
-- whichever migration last wrapped it (20261001050000 when present).
-- ===========================================================================

ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v18;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v18;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v18;
ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy_v17;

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
    IF p_aggregate_kind = 'external_record' THEN
        RETURN QUERY SELECT typed.checkpoint_id, typed.snapshot,
               typed.aggregate_version, typed.deleted, typed.source_event_id
          FROM public.company_current_external_record_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS typed;
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v18(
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
    IF p_aggregate_kind = 'external_record' THEN
        RETURN public.company_record_external_record_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v18(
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
    IF p_aggregate_kind = 'external_record' THEN
        RETURN public.company_rebuild_external_record_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v18(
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
    IF p_aggregate_kind = 'external_record' THEN
        RETURN public.company_register_external_record_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v17(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

-- ===========================================================================
-- Privileges. Every new function starts private; role DDL is conditional.
-- ===========================================================================

REVOKE ALL ON FUNCTION public.company_external_record_snapshot_utc(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_events_forbid_truncate() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_external_record(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_external_record_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_external_record_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_external_record_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_external_record_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_external_record_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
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
            public.company_record_external_record_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_external_record_projection(UUID, UUID, UUID),
            public.company_register_external_record_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_external_records TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_external_records TO hsm_company_readonly;
    END IF;
    FOREACH role_name IN ARRAY ARRAY['hsm_company_readonly', 'hsm_company_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT SELECT ON public.company_external_record_events TO %I',
                role_name
            );
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION '
                'public.company_external_record_snapshot_utc(JSONB), '
                'public.company_external_record_snapshot_normalize(JSONB), '
                'public.company_external_record_snapshot_is_valid(JSONB), '
                'public.company_replay_external_record(UUID, UUID), '
                'public.company_external_record_projection_drift(UUID, UUID), '
                'public.company_current_external_record_replay_checkpoint(UUID, UUID), '
                'public.company_current_replay_checkpoint(UUID, TEXT, UUID) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;
