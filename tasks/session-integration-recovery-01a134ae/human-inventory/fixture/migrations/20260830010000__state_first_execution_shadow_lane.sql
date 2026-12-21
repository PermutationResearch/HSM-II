-- Bounded state-first execution evidence and replay projection.
--
-- Beads/task/workflow/approval authority stays in its existing ledgers. The
-- model-owned JSON document here is deliberately run-scoped `working` state.

CREATE TABLE public.company_execution_state_schemas (
    schema_ref TEXT PRIMARY KEY,
    schema_version SMALLINT NOT NULL CHECK (schema_version > 0),
    json_schema JSONB NOT NULL CHECK (jsonb_typeof(json_schema) = 'object')
        CHECK (pg_column_size(json_schema) <= 65536),
    schema_digest TEXT NOT NULL CHECK (schema_digest ~ '^sha256:[0-9a-f]{64}$'),
    introduced_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (char_length(btrim(schema_ref)) BETWEEN 3 AND 128)
);

INSERT INTO public.company_execution_state_schemas(
    schema_ref, schema_version, json_schema, schema_digest
) VALUES (
    'engineering-verification.v1',
    1,
    '{"$id":"engineering-verification.v1","type":"object","additionalProperties":true}'::jsonb,
    'sha256:5f5eebd8fc88a90658a181fcc1881465efe9e0ceec0870f7ee558793fc99913a'
);

-- NOTE (repair): `public.agent_runs` is a VIEW over `agent_runs_stored`, so
-- `CREATE INDEX` on it fails with 42809 and took every `#[sqlx::test]` that runs
-- migrations down with it. The composite key this migration needs already exists
-- on the base table as `uq_agent_runs_company_id_id (company_id, id)`, so the
-- index is simply dropped here rather than retargeted.

CREATE TABLE public.company_execution_state_heads (
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    schema_ref TEXT NOT NULL REFERENCES public.company_execution_state_schemas(schema_ref),
    state_version BIGINT NOT NULL DEFAULT 0 CHECK (state_version >= 0),
    working_state JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(working_state) = 'object')
        CHECK (pg_column_size(working_state) <= 32768),
    state_digest TEXT NOT NULL CHECK (state_digest ~ '^sha256:[0-9a-f]{64}$'),
    last_transition_id UUID,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, run_id),
    -- NOTE (repair): retargeted from the `agent_runs` view to its base table;
    -- a FOREIGN KEY cannot reference a view.
    FOREIGN KEY (company_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, id) ON DELETE CASCADE
);

CREATE TABLE public.company_execution_state_turns (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    turn_key TEXT NOT NULL CHECK (char_length(btrim(turn_key)) BETWEEN 1 AND 256),
    workflow_class TEXT NOT NULL
        CHECK (workflow_class ~ '^[a-z0-9_]{3,64}$'),
    mode TEXT NOT NULL CHECK (mode IN ('shadow', 'state_first')),
    schema_ref TEXT NOT NULL REFERENCES public.company_execution_state_schemas(schema_ref),
    prepared_state_version BIGINT NOT NULL CHECK (prepared_state_version >= 0),
    prepared_state_digest TEXT NOT NULL CHECK (prepared_state_digest ~ '^sha256:[0-9a-f]{64}$'),
    prepared_working_state JSONB NOT NULL CHECK (jsonb_typeof(prepared_working_state) = 'object')
        CHECK (pg_column_size(prepared_working_state) <= 32768),
    authoritative JSONB NOT NULL CHECK (jsonb_typeof(authoritative) = 'object')
        CHECK (pg_column_size(authoritative) <= 262144),
    observation JSONB NOT NULL CHECK (pg_column_size(observation) <= 262144),
    fallback_policy JSONB NOT NULL CHECK (jsonb_typeof(fallback_policy) = 'object'),
    input_digest TEXT NOT NULL CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$'),
    prepared_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, run_id, turn_key),
    UNIQUE (company_id, run_id, id),
    -- NOTE (repair): retargeted from the `agent_runs` view to its base table;
    -- a FOREIGN KEY cannot reference a view.
    FOREIGN KEY (company_id, run_id)
        REFERENCES public.agent_runs_stored(company_id, id) ON DELETE CASCADE
);

CREATE TABLE public.company_execution_state_transitions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    turn_id UUID NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('shadow', 'state_first')),
    from_version BIGINT NOT NULL CHECK (from_version >= 0),
    to_version BIGINT NOT NULL CHECK (to_version = from_version + 1),
    previous_digest TEXT NOT NULL CHECK (previous_digest ~ '^sha256:[0-9a-f]{64}$'),
    next_digest TEXT NOT NULL CHECK (next_digest ~ '^sha256:[0-9a-f]{64}$'),
    proposal JSONB NOT NULL CHECK (jsonb_typeof(proposal) = 'object')
        CHECK (pg_column_size(proposal) <= 65536),
    settlement_digest TEXT NOT NULL CHECK (settlement_digest ~ '^sha256:[0-9a-f]{64}$'),
    next_working_state JSONB NOT NULL CHECK (jsonb_typeof(next_working_state) = 'object')
        CHECK (pg_column_size(next_working_state) <= 32768),
    current_runtime_action JSONB,
    action_drifted BOOLEAN,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, run_id, turn_id),
    UNIQUE (company_id, run_id, id),
    FOREIGN KEY (company_id, run_id, turn_id)
        REFERENCES public.company_execution_state_turns(company_id, run_id, id) ON DELETE CASCADE
);

ALTER TABLE public.company_execution_state_heads
    ADD CONSTRAINT company_execution_state_heads_last_transition_fk
    FOREIGN KEY (company_id, run_id, last_transition_id)
    REFERENCES public.company_execution_state_transitions(company_id, run_id, id)
    DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE public.company_execution_state_settlements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    turn_id UUID NOT NULL,
    transition_id UUID,
    status TEXT NOT NULL CHECK (status IN ('validated', 'refused', 'fallback')),
    reason_code TEXT,
    request_digest TEXT NOT NULL CHECK (request_digest ~ '^sha256:[0-9a-f]{64}$'),
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    settled_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, run_id, turn_id),
    FOREIGN KEY (company_id, run_id, turn_id)
        REFERENCES public.company_execution_state_turns(company_id, run_id, id) ON DELETE CASCADE,
    FOREIGN KEY (company_id, run_id, transition_id)
        REFERENCES public.company_execution_state_transitions(company_id, run_id, id),
    CHECK (
        (status = 'validated' AND transition_id IS NOT NULL AND reason_code IS NULL)
        OR (status IN ('refused', 'fallback') AND transition_id IS NULL AND reason_code IS NOT NULL)
    )
);

CREATE OR REPLACE FUNCTION public.company_execution_state_forbid_mutation()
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

CREATE OR REPLACE FUNCTION public.company_execution_schema_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_execution_state_schemas is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_execution_state_schemas_append_only
    BEFORE UPDATE OR DELETE ON public.company_execution_state_schemas
    FOR EACH ROW EXECUTE FUNCTION public.company_execution_schema_forbid_mutation();
CREATE TRIGGER company_execution_state_turns_append_only
    BEFORE UPDATE OR DELETE ON public.company_execution_state_turns
    FOR EACH ROW EXECUTE FUNCTION public.company_execution_state_forbid_mutation();
CREATE TRIGGER company_execution_state_transitions_append_only
    BEFORE UPDATE OR DELETE ON public.company_execution_state_transitions
    FOR EACH ROW EXECUTE FUNCTION public.company_execution_state_forbid_mutation();
CREATE TRIGGER company_execution_state_settlements_append_only
    BEFORE UPDATE OR DELETE ON public.company_execution_state_settlements
    FOR EACH ROW EXECUTE FUNCTION public.company_execution_state_forbid_mutation();

ALTER TABLE public.company_execution_state_heads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_execution_state_turns ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_execution_state_transitions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_execution_state_settlements ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_execution_state_heads_company_policy
    ON public.company_execution_state_heads
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_execution_state_turns_company_policy
    ON public.company_execution_state_turns
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_execution_state_transitions_company_policy
    ON public.company_execution_state_transitions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_execution_state_settlements_company_policy
    ON public.company_execution_state_settlements
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

COMMENT ON TABLE public.company_execution_state_heads IS
    'Replayable run-scoped model working-state head; never task, Beads, approval, workflow, budget, or effect authority.';
COMMENT ON TABLE public.company_execution_state_turns IS
    'Append-only exact input receipt for shadow/state-first model turns.';
COMMENT ON TABLE public.company_execution_state_transitions IS
    'Append-only validated state patches and action-comparison evidence.';
COMMENT ON TABLE public.company_execution_state_settlements IS
    'Append-only terminal turn outcome used for recovery after ambiguous settlement.';

REVOKE ALL ON FUNCTION public.company_execution_state_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_execution_schema_forbid_mutation() FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_execution_state_schemas FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_execution_state_heads FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_execution_state_turns FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_execution_state_transitions FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_execution_state_settlements FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_execution_state_schemas TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_execution_state_heads TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_execution_state_turns,
            public.company_execution_state_transitions,
            public.company_execution_state_settlements TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_execution_state_schemas,
            public.company_execution_state_heads,
            public.company_execution_state_turns,
            public.company_execution_state_transitions,
            public.company_execution_state_settlements TO hsm_company_readonly;
    END IF;
END
$$;
