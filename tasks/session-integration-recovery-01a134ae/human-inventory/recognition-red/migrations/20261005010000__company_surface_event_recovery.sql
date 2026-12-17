-- Keep Surface replay idempotent while allowing old event batches to be
-- compacted into a per-company snapshot watermark.

CREATE TABLE public.company_surface_event_compaction_state (
    company_id UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE,
    compacted_through_cursor BIGINT NOT NULL DEFAULT 0 CHECK (compacted_through_cursor >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE public.company_surface_snapshots (
    company_id UUID NOT NULL,
    surface_id UUID NOT NULL,
    run_id UUID NOT NULL,
    cursor BIGINT NOT NULL CHECK (cursor > 0),
    revision BIGINT NOT NULL CHECK (revision > 0),
    actor TEXT NOT NULL CHECK (length(actor) BETWEEN 1 AND 256),
    content JSONB NOT NULL,
    snapshot_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, surface_id),
    FOREIGN KEY (company_id, surface_id)
        REFERENCES public.company_surface_documents(company_id, id) ON DELETE RESTRICT
);

CREATE INDEX company_surface_snapshots_run_idx
    ON public.company_surface_snapshots(company_id, run_id, surface_id);

-- The idempotency result outlives its event row. Publish/update retries still
-- return the accepted document, and interaction retries still return their
-- original cursor and delivery references after event compaction.
CREATE TABLE public.company_surface_idempotency (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    actor TEXT NOT NULL CHECK (length(actor) BETWEEN 1 AND 256),
    idempotency_key TEXT NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 128),
    surface_id UUID NOT NULL,
    cursor BIGINT NOT NULL CHECK (cursor > 0),
    event_type TEXT NOT NULL CHECK (event_type IN ('published', 'surface.action', 'surface.change', 'surface.submit')),
    request_sha256 TEXT NOT NULL CHECK (request_sha256 ~ '^[0-9a-f]{64}$'),
    response_document JSONB,
    response JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, actor, idempotency_key),
    CHECK ((response_document IS NOT NULL) <> (response IS NOT NULL)),
    FOREIGN KEY (company_id, surface_id)
        REFERENCES public.company_surface_documents(company_id, id) ON DELETE RESTRICT
);

INSERT INTO public.company_surface_idempotency (
    company_id, actor, idempotency_key, surface_id, cursor, event_type,
    request_sha256, response_document, response, created_at
)
SELECT company_id,
       actor,
       idempotency_key,
       surface_id,
       cursor,
       event_type,
       request_sha256,
       CASE WHEN event_type = 'published' THEN content END,
       CASE WHEN event_type <> 'published' THEN jsonb_build_object(
           'cursor', cursor,
           'surfaceId', surface_id,
           'revision', input->'revision',
           'eventType', event_type,
           'inputId', input->'inputId',
           'threadId', input->'threadId',
           'replayed', false
       ) END,
       created_at
  FROM public.company_surface_events
ON CONFLICT (company_id, actor, idempotency_key) DO NOTHING;

CREATE TABLE public.company_surface_compaction_guard (
    transaction_id BIGINT NOT NULL,
    company_id UUID NOT NULL,
    through_cursor BIGINT NOT NULL,
    PRIMARY KEY (transaction_id, company_id)
);
REVOKE ALL ON public.company_surface_compaction_guard FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_surface_events_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER
SET search_path = pg_catalog, public AS $$
DECLARE
    compactor_owner NAME;
BEGIN
    IF TG_OP = 'DELETE' THEN
        SELECT pg_catalog.pg_get_userbyid(proowner)
          INTO compactor_owner
          FROM pg_catalog.pg_proc
         WHERE oid = 'public.company_surface_compact_events(uuid,bigint)'::regprocedure;

        IF current_user = compactor_owner AND EXISTS (
            SELECT 1
              FROM public.company_surface_compaction_guard guard
             WHERE guard.transaction_id = pg_catalog.txid_current()
               AND guard.company_id = OLD.company_id
               AND OLD.cursor <= guard.through_cursor
        ) THEN
            RETURN OLD;
        END IF;

        IF pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        ) THEN
            RETURN OLD;
        END IF;
    END IF;

    RAISE EXCEPTION 'company_surface_events are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_surface_compact_events(
    p_company_id UUID,
    p_through_cursor BIGINT
)
RETURNS BIGINT
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_cursor BIGINT;
    current_cursor BIGINT;
    cutoff_cursor BIGINT;
BEGIN
    IF p_company_id IS DISTINCT FROM public.app_current_company_id() THEN
        RAISE EXCEPTION 'Surface compaction requires the active company context'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_through_cursor < 1 THEN
        RAISE EXCEPTION 'Surface compaction cursor must be positive'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Surface writers take the same lock before assigning event cursors. This
    -- makes the watermark a committed prefix even when publishers race.
    PERFORM pg_catalog.pg_advisory_xact_lock(
        pg_catalog.hashtextextended(p_company_id::TEXT, 731905)
    );
    PERFORM id
      FROM public.company_surface_documents
     WHERE company_id = p_company_id
     ORDER BY id
     FOR UPDATE;

    INSERT INTO public.company_surface_event_compaction_state(company_id)
    VALUES (p_company_id)
    ON CONFLICT (company_id) DO NOTHING;

    SELECT compacted_through_cursor
      INTO previous_cursor
      FROM public.company_surface_event_compaction_state
     WHERE company_id = p_company_id
     FOR UPDATE;
    SELECT COALESCE(MAX(cursor), 0)
      INTO current_cursor
      FROM public.company_surface_events
     WHERE company_id = p_company_id;
    cutoff_cursor := LEAST(p_through_cursor, current_cursor);

    IF cutoff_cursor <= previous_cursor THEN
        RETURN previous_cursor;
    END IF;

    INSERT INTO public.company_surface_snapshots (
        company_id, surface_id, run_id, cursor, revision, actor, content, snapshot_at
    )
    SELECT p_company_id,
           latest.surface_id,
           (latest.content #>> '{content,runId}')::UUID,
           latest.cursor,
           latest.revision,
           latest.actor,
           latest.content,
           clock_timestamp()
      FROM (
          SELECT DISTINCT ON (surface_id)
                 surface_id, cursor, revision, actor, content
            FROM public.company_surface_events
           WHERE company_id = p_company_id
             AND cursor > previous_cursor
             AND cursor <= cutoff_cursor
           ORDER BY surface_id, cursor DESC
      ) latest
    ON CONFLICT (company_id, surface_id) DO UPDATE
       SET run_id = EXCLUDED.run_id,
           cursor = EXCLUDED.cursor,
           revision = EXCLUDED.revision,
           actor = EXCLUDED.actor,
           content = EXCLUDED.content,
           snapshot_at = EXCLUDED.snapshot_at;

    INSERT INTO public.company_surface_compaction_guard AS existing_guard(transaction_id, company_id, through_cursor)
    VALUES (pg_catalog.txid_current(), p_company_id, cutoff_cursor)
    ON CONFLICT (transaction_id, company_id)
    DO UPDATE SET through_cursor = GREATEST(
        existing_guard.through_cursor,
        EXCLUDED.through_cursor
    );

    DELETE FROM public.company_surface_events
     WHERE company_id = p_company_id
       AND cursor <= cutoff_cursor;

    UPDATE public.company_surface_event_compaction_state
       SET compacted_through_cursor = cutoff_cursor,
           updated_at = clock_timestamp()
     WHERE company_id = p_company_id;

    DELETE FROM public.company_surface_compaction_guard
     WHERE transaction_id = pg_catalog.txid_current()
       AND company_id = p_company_id;
    RETURN cutoff_cursor;
END
$$;

ALTER TABLE public.company_surface_event_compaction_state ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_event_compaction_state FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_compaction_state_tenant_isolation
    ON public.company_surface_event_compaction_state
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.company_surface_snapshots ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_snapshots FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_snapshots_tenant_isolation
    ON public.company_surface_snapshots
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.company_surface_idempotency ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_surface_idempotency FORCE ROW LEVEL SECURITY;
CREATE POLICY company_surface_idempotency_tenant_isolation
    ON public.company_surface_idempotency
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_surface_event_compaction_state,
              public.company_surface_snapshots,
              public.company_surface_idempotency
FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_surface_compact_events(UUID, BIGINT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_surface_event_compaction_state TO hsm_company_runtime;
        GRANT SELECT ON public.company_surface_snapshots TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_surface_idempotency TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_surface_compact_events(UUID, BIGINT) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_surface_event_compaction_state,
                        public.company_surface_snapshots,
                        public.company_surface_idempotency
        TO hsm_company_readonly;
    END IF;
END
$$;
