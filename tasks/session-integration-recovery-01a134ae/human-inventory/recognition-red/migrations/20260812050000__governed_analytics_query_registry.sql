-- Governed Analytics: immutable approved-query authority and reproducible answer receipts.
--
-- These are Company OS control-ledger tables. Analytical/source data remains read-only; the
-- runtime records approval and publication evidence through its governed ledger lane.

CREATE TABLE company_analytics_query_definitions (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    query_key   TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by  TEXT NOT NULL,

    CONSTRAINT company_analytics_query_definitions_key_check
        CHECK (query_key ~ '^[a-z0-9][a-z0-9._-]{0,190}[a-z0-9]$'),
    CONSTRAINT company_analytics_query_definitions_actor_check
        CHECK (length(btrim(created_by)) > 0),
    UNIQUE (company_id, query_key),
    UNIQUE (company_id, id)
);

CREATE TABLE company_analytics_query_versions (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    definition_id        UUID NOT NULL,
    version              INTEGER NOT NULL,
    predecessor_id       UUID,
    sql_text             TEXT NOT NULL,
    sql_digest           TEXT NOT NULL,
    parameter_order      JSONB NOT NULL DEFAULT '[]'::jsonb,
    parameter_schema     JSONB NOT NULL,
    result_schema        JSONB NOT NULL,
    units                JSONB NOT NULL DEFAULT '{}'::jsonb,
    ontology_version     TEXT NOT NULL,
    definition_versions  JSONB NOT NULL,
    validation_policy    JSONB NOT NULL,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by           TEXT NOT NULL,

    CONSTRAINT company_analytics_query_versions_definition_fk
        FOREIGN KEY (company_id, definition_id)
        REFERENCES company_analytics_query_definitions(company_id, id),
    CONSTRAINT company_analytics_query_versions_predecessor_fk
        FOREIGN KEY (definition_id, predecessor_id)
        REFERENCES company_analytics_query_versions(definition_id, id),
    CONSTRAINT company_analytics_query_versions_version_check CHECK (version > 0),
    CONSTRAINT company_analytics_query_versions_sql_check
        CHECK (length(btrim(sql_text)) > 0 AND octet_length(sql_text) <= 262144),
    CONSTRAINT company_analytics_query_versions_digest_check
        CHECK (sql_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_analytics_query_versions_parameter_order_check
        CHECK (jsonb_typeof(parameter_order) = 'array'),
    CONSTRAINT company_analytics_query_versions_parameter_schema_check
        CHECK (jsonb_typeof(parameter_schema) = 'object'),
    CONSTRAINT company_analytics_query_versions_result_schema_check
        CHECK (jsonb_typeof(result_schema) = 'object'),
    CONSTRAINT company_analytics_query_versions_units_check
        CHECK (jsonb_typeof(units) = 'object'),
    CONSTRAINT company_analytics_query_versions_ontology_check
        CHECK (length(btrim(ontology_version)) > 0),
    CONSTRAINT company_analytics_query_versions_definition_versions_check
        CHECK (jsonb_typeof(definition_versions) = 'object'),
    CONSTRAINT company_analytics_query_versions_validation_policy_check
        CHECK (jsonb_typeof(validation_policy) = 'object'),
    CONSTRAINT company_analytics_query_versions_actor_check
        CHECK (length(btrim(created_by)) > 0),
    UNIQUE (definition_id, version),
    UNIQUE (definition_id, sql_digest),
    UNIQUE (definition_id, id),
    UNIQUE (company_id, id)
);

CREATE INDEX company_analytics_query_versions_latest_idx
    ON company_analytics_query_versions(definition_id, version DESC);

CREATE TABLE company_analytics_query_approval_events (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    definition_id  UUID NOT NULL,
    version_id     UUID NOT NULL,
    sequence       INTEGER NOT NULL DEFAULT 1,
    status         TEXT NOT NULL,
    evidence       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by     TEXT NOT NULL,

    CONSTRAINT company_analytics_query_approval_version_company_fk
        FOREIGN KEY (company_id, version_id)
        REFERENCES company_analytics_query_versions(company_id, id),
    CONSTRAINT company_analytics_query_approval_version_identity_fk
        FOREIGN KEY (definition_id, version_id)
        REFERENCES company_analytics_query_versions(definition_id, id),
    CONSTRAINT company_analytics_query_approval_sequence_check CHECK (sequence > 0),
    CONSTRAINT company_analytics_query_approval_status_check
        CHECK (status IN ('draft', 'approved', 'rejected', 'retired')),
    CONSTRAINT company_analytics_query_approval_evidence_check
        CHECK (jsonb_typeof(evidence) = 'object'),
    CONSTRAINT company_analytics_query_approval_actor_check
        CHECK (length(btrim(created_by)) > 0),
    UNIQUE (version_id, sequence),
    UNIQUE (company_id, id),
    UNIQUE (id, version_id, sequence)
);

CREATE INDEX company_analytics_query_approval_latest_idx
    ON company_analytics_query_approval_events(version_id, sequence DESC);

CREATE TABLE company_analytics_query_execution_receipts (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    request_id            UUID NOT NULL,
    principal             TEXT NOT NULL,
    permission_context    JSONB NOT NULL,
    permission_digest     TEXT NOT NULL,
    query_definition_id   UUID NOT NULL,
    query_version_id      UUID NOT NULL,
    approval_event_id     UUID NOT NULL,
    approval_sequence     INTEGER NOT NULL,
    query_key             TEXT NOT NULL,
    query_version         INTEGER NOT NULL,
    sql_digest            TEXT NOT NULL,
    bound_parameters      JSONB NOT NULL,
    parameters_digest     TEXT NOT NULL,
    data_snapshot         TEXT NOT NULL,
    data_snapshot_digest  TEXT NOT NULL,
    result                JSONB NOT NULL,
    result_digest         TEXT NOT NULL,
    validation_state      JSONB NOT NULL,
    quality_state         JSONB NOT NULL,
    warnings              JSONB NOT NULL DEFAULT '[]'::jsonb,
    trace_id              UUID,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_analytics_execution_version_company_fk
        FOREIGN KEY (company_id, query_version_id)
        REFERENCES company_analytics_query_versions(company_id, id),
    CONSTRAINT company_analytics_execution_version_identity_fk
        FOREIGN KEY (query_definition_id, query_version_id)
        REFERENCES company_analytics_query_versions(definition_id, id),
    CONSTRAINT company_analytics_execution_approval_company_fk
        FOREIGN KEY (company_id, approval_event_id)
        REFERENCES company_analytics_query_approval_events(company_id, id),
    CONSTRAINT company_analytics_execution_approval_identity_fk
        FOREIGN KEY (approval_event_id, query_version_id, approval_sequence)
        REFERENCES company_analytics_query_approval_events(id, version_id, sequence),
    CONSTRAINT company_analytics_execution_principal_check
        CHECK (length(btrim(principal)) > 0),
    CONSTRAINT company_analytics_execution_query_version_check
        CHECK (query_version > 0 AND approval_sequence > 0),
    CONSTRAINT company_analytics_execution_permission_context_check
        CHECK (jsonb_typeof(permission_context) = 'object'),
    CONSTRAINT company_analytics_execution_parameters_check
        CHECK (jsonb_typeof(bound_parameters) = 'object'),
    CONSTRAINT company_analytics_execution_result_check
        CHECK (jsonb_typeof(result) IN ('array', 'object')),
    CONSTRAINT company_analytics_execution_validation_check
        CHECK (jsonb_typeof(validation_state) = 'object'),
    CONSTRAINT company_analytics_execution_quality_check
        CHECK (jsonb_typeof(quality_state) = 'object'),
    CONSTRAINT company_analytics_execution_warnings_check
        CHECK (jsonb_typeof(warnings) = 'array'),
    CONSTRAINT company_analytics_execution_digest_check CHECK (
        permission_digest ~ '^sha256:[0-9a-f]{64}$'
        AND sql_digest ~ '^sha256:[0-9a-f]{64}$'
        AND parameters_digest ~ '^sha256:[0-9a-f]{64}$'
        AND data_snapshot_digest ~ '^sha256:[0-9a-f]{64}$'
        AND result_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    UNIQUE (company_id, request_id),
    UNIQUE (company_id, id)
);

CREATE INDEX company_analytics_execution_receipts_query_idx
    ON company_analytics_query_execution_receipts(
        company_id, query_definition_id, query_version, created_at DESC
    );

CREATE TABLE company_analytics_answer_receipts (
    id                         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                 UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    execution_receipt_id       UUID NOT NULL,
    selected_model_provider    TEXT NOT NULL,
    selected_model_id          TEXT NOT NULL,
    selected_model_version     TEXT NOT NULL,
    provider_reported_model    TEXT NOT NULL,
    model_policy_digest        TEXT NOT NULL,
    narrative                  TEXT NOT NULL,
    claim_validation           JSONB NOT NULL,
    faithfulness_status        TEXT NOT NULL,
    qualification              TEXT,
    final_output_digest        TEXT NOT NULL,
    trace_id                   UUID NOT NULL,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_analytics_answer_execution_fk
        FOREIGN KEY (company_id, execution_receipt_id)
        REFERENCES company_analytics_query_execution_receipts(company_id, id),
    CONSTRAINT company_analytics_answer_model_check CHECK (
        length(btrim(selected_model_provider)) > 0
        AND length(btrim(selected_model_id)) > 0
        AND length(btrim(selected_model_version)) > 0
        AND length(btrim(provider_reported_model)) > 0
    ),
    CONSTRAINT company_analytics_answer_narrative_check
        CHECK (octet_length(narrative) <= 1048576),
    CONSTRAINT company_analytics_answer_claim_validation_check
        CHECK (jsonb_typeof(claim_validation) = 'object'),
    CONSTRAINT company_analytics_answer_faithfulness_check
        CHECK (faithfulness_status IN ('proven', 'qualified', 'refused')),
    CONSTRAINT company_analytics_answer_digest_check CHECK (
        model_policy_digest ~ '^sha256:[0-9a-f]{64}$'
        AND final_output_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    UNIQUE (company_id, id)
);

CREATE OR REPLACE FUNCTION company_analytics_query_version_insert_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    latest_version INTEGER;
    latest_id UUID;
BEGIN
    PERFORM id FROM company_analytics_query_definitions
     WHERE company_id = NEW.company_id AND id = NEW.definition_id
     FOR KEY SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query definition does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT version, id INTO latest_version, latest_id
      FROM company_analytics_query_versions
     WHERE definition_id = NEW.definition_id
     ORDER BY version DESC
     LIMIT 1;
    IF latest_version IS NULL THEN
        IF NEW.version <> 1 OR NEW.predecessor_id IS NOT NULL THEN
            RAISE EXCEPTION 'first analytics query version must be version 1 with no predecessor'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF NEW.version <> latest_version + 1 OR NEW.predecessor_id IS DISTINCT FROM latest_id THEN
        RAISE EXCEPTION 'analytics query versions must form one monotonic predecessor chain'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_analytics_query_version_insert_guard_trg
    BEFORE INSERT ON company_analytics_query_versions
    FOR EACH ROW EXECUTE FUNCTION company_analytics_query_version_insert_guard();

CREATE OR REPLACE FUNCTION company_analytics_query_approval_transition_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_status TEXT;
    current_sequence INTEGER;
BEGIN
    PERFORM id FROM company_analytics_query_versions
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.definition_id
       AND id = NEW.version_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query version does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT status, sequence INTO current_status, current_sequence
      FROM company_analytics_query_approval_events
     WHERE version_id = NEW.version_id
     ORDER BY sequence DESC
     LIMIT 1;

    IF current_status IS NULL THEN
        IF NEW.status <> 'draft' THEN
            RAISE EXCEPTION 'the first analytics query approval event must be draft'
                USING ERRCODE = 'check_violation';
        END IF;
        NEW.sequence := 1;
    ELSIF current_status = 'draft' AND NEW.status IN ('approved', 'rejected') THEN
        NEW.sequence := current_sequence + 1;
    ELSIF current_status = 'approved' AND NEW.status = 'retired' THEN
        NEW.sequence := current_sequence + 1;
    ELSE
        RAISE EXCEPTION 'invalid analytics query approval transition from % to %',
            current_status, NEW.status USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_analytics_query_approval_transition_guard_trg
    BEFORE INSERT ON company_analytics_query_approval_events
    FOR EACH ROW EXECUTE FUNCTION company_analytics_query_approval_transition_guard();

CREATE OR REPLACE FUNCTION company_analytics_execution_current_approval_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_event_id UUID;
    current_sequence INTEGER;
    current_status TEXT;
BEGIN
    PERFORM id FROM company_analytics_query_versions
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.query_definition_id
       AND id = NEW.query_version_id
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query version does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT id, sequence, status
      INTO current_event_id, current_sequence, current_status
      FROM company_analytics_query_approval_events
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.query_definition_id
       AND version_id = NEW.query_version_id
     ORDER BY sequence DESC
     LIMIT 1;

    IF current_status IS DISTINCT FROM 'approved'
       OR current_event_id IS DISTINCT FROM NEW.approval_event_id
       OR current_sequence IS DISTINCT FROM NEW.approval_sequence THEN
        RAISE EXCEPTION 'analytics execution receipt requires the current approved query event'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_analytics_execution_current_approval_guard_trg
    BEFORE INSERT ON company_analytics_query_execution_receipts
    FOR EACH ROW EXECUTE FUNCTION company_analytics_execution_current_approval_guard();

CREATE OR REPLACE FUNCTION company_analytics_append_only_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_analytics_query_definitions_immutable_trg
    BEFORE UPDATE OR DELETE ON company_analytics_query_definitions
    FOR EACH ROW EXECUTE FUNCTION company_analytics_append_only_guard();
CREATE TRIGGER company_analytics_query_versions_immutable_trg
    BEFORE UPDATE OR DELETE ON company_analytics_query_versions
    FOR EACH ROW EXECUTE FUNCTION company_analytics_append_only_guard();
CREATE TRIGGER company_analytics_query_approval_events_immutable_trg
    BEFORE UPDATE OR DELETE ON company_analytics_query_approval_events
    FOR EACH ROW EXECUTE FUNCTION company_analytics_append_only_guard();
CREATE TRIGGER company_analytics_query_execution_receipts_immutable_trg
    BEFORE UPDATE OR DELETE ON company_analytics_query_execution_receipts
    FOR EACH ROW EXECUTE FUNCTION company_analytics_append_only_guard();
CREATE TRIGGER company_analytics_answer_receipts_immutable_trg
    BEFORE UPDATE OR DELETE ON company_analytics_answer_receipts
    FOR EACH ROW EXECUTE FUNCTION company_analytics_append_only_guard();

ALTER TABLE company_analytics_query_definitions ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_analytics_query_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_analytics_query_approval_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_analytics_query_execution_receipts ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_analytics_answer_receipts ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON company_analytics_query_definitions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_analytics_query_versions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_analytics_query_approval_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_analytics_query_execution_receipts
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_analytics_answer_receipts
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON company_analytics_query_definitions,
            company_analytics_query_versions, company_analytics_query_approval_events,
            company_analytics_query_execution_receipts, company_analytics_answer_receipts
        TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_analytics_query_definitions,
            company_analytics_query_versions, company_analytics_query_approval_events,
            company_analytics_query_execution_receipts, company_analytics_answer_receipts
        TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_analytics_query_versions IS
    'Immutable versioned analytical SQL plus semantic, unit, parameter, result and validation contracts.';
COMMENT ON TABLE company_analytics_query_approval_events IS
    'Append-only approval lifecycle. Only the latest approved event authorizes regulated execution.';
COMMENT ON TABLE company_analytics_query_execution_receipts IS
    'Canonical governed numerical-result receipt binding identity, permissions, approved SQL, snapshot, validation and quality.';
COMMENT ON TABLE company_analytics_answer_receipts IS
    'Canonical publication receipt binding a validated result to exact model identity, claim validation, trace and final output.';
