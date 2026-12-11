-- Bind decision evidence to independently governed execution and settlement.
--
-- These ledgers do not dispatch tools, consume approvals, or grant authority.
-- They preserve immutable references to execution facts already owned by the
-- command runner or the replay-verified tool-execution stream.

CREATE TABLE public.company_decision_execution_bindings (
    company_id UUID NOT NULL,
    episode_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    source_kind TEXT NOT NULL CHECK (source_kind IN (
        'command_execution', 'tool_execution'
    )),
    source_execution_id UUID NOT NULL,
    source_event_id UUID REFERENCES public.company_tool_execution_events(id)
        ON DELETE RESTRICT,
    source_version BIGINT CHECK (source_version IS NULL OR source_version > 0),
    source_status TEXT NOT NULL CHECK (char_length(btrim(source_status)) > 0),
    source_document JSONB NOT NULL CHECK (jsonb_typeof(source_document) = 'object'),
    source_digest TEXT NOT NULL CHECK (source_digest ~ '^sha256:[0-9a-f]{64}$'),
    bound_by TEXT NOT NULL CHECK (char_length(btrim(bound_by)) > 0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, episode_id, id),
    UNIQUE (company_id, episode_id, source_kind, source_execution_id),
    CONSTRAINT company_decision_execution_binding_root_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_execution_binding_source_shape CHECK (
        (
            source_kind = 'command_execution'
            AND source_event_id IS NULL
            AND source_version IS NULL
        ) OR (
            source_kind = 'tool_execution'
            AND source_event_id IS NOT NULL
            AND source_version IS NOT NULL
        )
    )
);

CREATE INDEX company_decision_execution_bindings_episode_idx
    ON public.company_decision_execution_bindings(company_id, episode_id, bound_at, id);

CREATE TABLE public.company_decision_settlement_bindings (
    company_id UUID NOT NULL,
    episode_id UUID NOT NULL,
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    execution_binding_id UUID NOT NULL,
    evidence_kind TEXT NOT NULL DEFAULT 'governed_tool_execution_event'
        CHECK (evidence_kind = 'governed_tool_execution_event'),
    source_event_id UUID NOT NULL REFERENCES public.company_tool_execution_events(id)
        ON DELETE RESTRICT,
    source_version BIGINT NOT NULL CHECK (source_version > 0),
    disposition TEXT NOT NULL CHECK (disposition IN ('committed', 'failed', 'unknown')),
    evidence_document JSONB NOT NULL CHECK (jsonb_typeof(evidence_document) = 'object'),
    evidence_digest TEXT NOT NULL CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    bound_by TEXT NOT NULL CHECK (char_length(btrim(bound_by)) > 0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, episode_id, execution_binding_id, source_version),
    CONSTRAINT company_decision_settlement_binding_execution_fk
        FOREIGN KEY (company_id, episode_id, execution_binding_id)
        REFERENCES public.company_decision_execution_bindings(company_id, episode_id, id)
        ON DELETE RESTRICT
);

CREATE INDEX company_decision_settlement_bindings_episode_idx
    ON public.company_decision_settlement_bindings(company_id, episode_id, bound_at, id);

CREATE OR REPLACE FUNCTION public.company_decision_execution_binding_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    canonical_document JSONB;
    canonical_status TEXT;
    canonical_event_id UUID;
    canonical_version BIGINT;
    canonical_recorded_at TIMESTAMPTZ;
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_decision_episode_events
         WHERE company_id = NEW.company_id
           AND episode_id = NEW.episode_id
           AND event_kind = 'decision_resolved'
    ) THEN
        RAISE EXCEPTION 'decision execution binding requires a resolved decision'
            USING ERRCODE = '23514';
    END IF;

    IF NEW.source_kind = 'command_execution' THEN
        SELECT receipt, status, recorded_at
          INTO canonical_document, canonical_status, canonical_recorded_at
          FROM public.company_command_execution_receipts
         WHERE execution_id = NEW.source_execution_id
           AND company_id = NEW.company_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'company command execution receipt not found'
                USING ERRCODE = '23503';
        END IF;
    ELSE
        SELECT event.snapshot, event.snapshot ->> 'status', event.id,
               event.aggregate_version, event.created_at
          INTO canonical_document, canonical_status, canonical_event_id,
               canonical_version, canonical_recorded_at
          FROM public.company_tool_execution_events event
         WHERE event.company_id = NEW.company_id
           AND event.execution_id = NEW.source_execution_id
           AND event.id = NEW.source_event_id
           AND event.aggregate_version = NEW.source_version;
        IF NOT FOUND OR canonical_document IS NULL THEN
            RAISE EXCEPTION 'company tool execution event not found or deleted'
                USING ERRCODE = '23503';
        END IF;
        IF canonical_event_id IS DISTINCT FROM NEW.source_event_id
           OR canonical_version IS DISTINCT FROM NEW.source_version THEN
            RAISE EXCEPTION 'company tool execution identity mismatch'
                USING ERRCODE = '23514';
        END IF;
    END IF;

    IF NEW.source_document IS DISTINCT FROM canonical_document
       OR NEW.source_status IS DISTINCT FROM canonical_status THEN
        RAISE EXCEPTION 'decision execution binding does not match canonical execution evidence'
            USING ERRCODE = '23514';
    END IF;
    IF NEW.bound_at < canonical_recorded_at THEN
        RAISE EXCEPTION 'decision execution binding predates its source evidence'
            USING ERRCODE = '23514';
    END IF;
    NEW.source_digest := 'sha256:' || encode(
        pg_catalog.sha256(convert_to(NEW.source_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_decision_settlement_binding_validate()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    execution_source_kind TEXT;
    execution_source_id UUID;
    canonical_document JSONB;
    canonical_state TEXT;
    canonical_disposition TEXT;
    canonical_recorded_at TIMESTAMPTZ;
BEGIN
    SELECT source_kind, source_execution_id
      INTO execution_source_kind, execution_source_id
      FROM public.company_decision_execution_bindings
     WHERE company_id = NEW.company_id
       AND episode_id = NEW.episode_id
       AND id = NEW.execution_binding_id;
    IF NOT FOUND OR execution_source_kind <> 'tool_execution' THEN
        RAISE EXCEPTION 'decision settlement requires governed tool evidence'
            USING ERRCODE = '23514';
    END IF;

    SELECT event.snapshot, event.snapshot #>> '{flow,governed_effect,state}', event.created_at
      INTO canonical_document, canonical_state, canonical_recorded_at
      FROM public.company_tool_execution_events event
     WHERE event.company_id = NEW.company_id
       AND event.execution_id = execution_source_id
       AND event.id = NEW.source_event_id
       AND event.aggregate_version = NEW.source_version;
    IF NOT FOUND OR canonical_document IS NULL THEN
        RAISE EXCEPTION 'settlement tool execution event not found or deleted'
            USING ERRCODE = '23503';
    END IF;

    canonical_disposition := CASE canonical_state
        WHEN 'committed' THEN 'committed'
        WHEN 'failed' THEN 'failed'
        WHEN 'reconcile_required' THEN 'unknown'
        ELSE NULL
    END;
    IF canonical_disposition IS NULL THEN
        RAISE EXCEPTION 'tool execution event is not authoritative settlement evidence'
            USING ERRCODE = '23514';
    END IF;
    IF NEW.evidence_document IS DISTINCT FROM canonical_document
       OR NEW.disposition IS DISTINCT FROM canonical_disposition THEN
        RAISE EXCEPTION 'decision settlement does not match canonical tool evidence'
            USING ERRCODE = '23514';
    END IF;
    IF NEW.bound_at < canonical_recorded_at THEN
        RAISE EXCEPTION 'decision settlement predates its source evidence'
            USING ERRCODE = '23514';
    END IF;
    NEW.evidence_digest := 'sha256:' || encode(
        pg_catalog.sha256(convert_to(NEW.evidence_document::text, 'UTF8')), 'hex'
    );
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_decision_execution_bindings_validate
    BEFORE INSERT ON public.company_decision_execution_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_execution_binding_validate();

CREATE TRIGGER company_decision_settlement_bindings_validate
    BEFORE INSERT ON public.company_decision_settlement_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_settlement_binding_validate();

CREATE TRIGGER company_decision_execution_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_execution_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

CREATE TRIGGER company_decision_settlement_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_settlement_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

ALTER TABLE public.company_decision_execution_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_execution_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_execution_bindings_tenant_isolation
ON public.company_decision_execution_bindings
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_decision_settlement_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_settlement_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_settlement_bindings_tenant_isolation
ON public.company_decision_settlement_bindings
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON
            public.company_decision_execution_bindings,
            public.company_decision_settlement_bindings
        TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON
            public.company_decision_execution_bindings,
            public.company_decision_settlement_bindings
        TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON
            public.company_decision_execution_bindings,
            public.company_decision_settlement_bindings
        TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON
            public.company_decision_execution_bindings,
            public.company_decision_settlement_bindings
        TO hsm_admin;
    END IF;
END
$$;

COMMENT ON TABLE public.company_decision_execution_bindings IS
    'Append-only links from resolved decisions to execution evidence authorized and recorded elsewhere.';
COMMENT ON TABLE public.company_decision_settlement_bindings IS
    'Append-only settlement snapshots derived from replay-verified governed tool-execution events; never caller-asserted settlement.';
