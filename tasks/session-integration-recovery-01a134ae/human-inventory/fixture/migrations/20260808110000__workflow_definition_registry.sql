-- Immutable, tenant-scoped workflow definition registry (hsm-80yk.2).
--
-- Definitions are stable company-local identities. Authored source and compiled
-- workflow IR live in immutable version rows; archive is a one-way lifecycle
-- transition on the identity. Nothing in these tables schedules or executes a
-- workflow: canonical tasks, runs, admission, settlement and spend remain the
-- only runtime authority.

CREATE TABLE company_workflow_definitions (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    slug        TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by  TEXT NOT NULL,
    archived_at TIMESTAMPTZ,
    archived_by TEXT,

    CONSTRAINT company_workflow_definitions_slug_check
        CHECK (slug ~ '^[a-z0-9](?:[a-z0-9-]{0,126}[a-z0-9])?$'),
    CONSTRAINT company_workflow_definitions_actor_check
        CHECK (length(btrim(created_by)) > 0),
    CONSTRAINT company_workflow_definitions_archive_check
        CHECK (
            (archived_at IS NULL AND archived_by IS NULL)
            OR (archived_at IS NOT NULL AND length(btrim(archived_by)) > 0)
        ),
    UNIQUE (company_id, slug),
    UNIQUE (company_id, id)
);

CREATE TABLE company_workflow_definition_versions (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    definition_id      UUID NOT NULL,
    version            INTEGER NOT NULL,
    predecessor_id     UUID,
    source_text        TEXT NOT NULL,
    source_hash        TEXT NOT NULL,
    definition_hash    TEXT NOT NULL,
    compiled_ir        JSONB NOT NULL,
    provenance         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by         TEXT NOT NULL,

    CONSTRAINT company_workflow_definition_versions_parent_fk
        FOREIGN KEY (company_id, definition_id)
        REFERENCES company_workflow_definitions(company_id, id),
    CONSTRAINT company_workflow_definition_versions_version_check
        CHECK (version > 0),
    CONSTRAINT company_workflow_definition_versions_source_check
        CHECK (length(btrim(source_text)) > 0 AND octet_length(source_text) <= 262144),
    CONSTRAINT company_workflow_definition_versions_source_hash_check
        CHECK (source_hash ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_workflow_definition_versions_definition_hash_check
        CHECK (definition_hash ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_workflow_definition_versions_schema_check
        CHECK (compiled_ir ->> 'schema' = 'hsm.company_os.workflow_definition.v2'),
    CONSTRAINT company_workflow_definition_versions_provenance_check
        CHECK (jsonb_typeof(provenance) = 'object'),
    CONSTRAINT company_workflow_definition_versions_actor_check
        CHECK (length(btrim(created_by)) > 0),
    UNIQUE (definition_id, version),
    UNIQUE (definition_id, definition_hash),
    UNIQUE (definition_id, id),
    UNIQUE (company_id, id),
    CONSTRAINT company_workflow_definition_versions_predecessor_fk
        FOREIGN KEY (definition_id, predecessor_id)
        REFERENCES company_workflow_definition_versions(definition_id, id)
);

CREATE INDEX company_workflow_definition_versions_latest_idx
    ON company_workflow_definition_versions(definition_id, version DESC);
CREATE INDEX company_workflow_definition_versions_hash_idx
    ON company_workflow_definition_versions(company_id, definition_hash);

-- Promotion is append-only evidence. The latest event is the projected status;
-- a version row is never rewritten when its readiness changes.
CREATE TABLE company_workflow_definition_promotion_events (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    definition_id  UUID NOT NULL,
    version_id     UUID NOT NULL,
    sequence       INTEGER NOT NULL,
    status         TEXT NOT NULL,
    evidence       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by     TEXT NOT NULL,

    CONSTRAINT company_workflow_definition_promotion_version_fk
        FOREIGN KEY (company_id, version_id)
        REFERENCES company_workflow_definition_versions(company_id, id),
    CONSTRAINT company_workflow_definition_promotion_definition_fk
        FOREIGN KEY (definition_id, version_id)
        REFERENCES company_workflow_definition_versions(definition_id, id),
    CONSTRAINT company_workflow_definition_promotion_status_check
        CHECK (status IN ('draft', 'candidate', 'promoted', 'deprecated')),
    CONSTRAINT company_workflow_definition_promotion_sequence_check
        CHECK (sequence > 0),
    CONSTRAINT company_workflow_definition_promotion_evidence_check
        CHECK (jsonb_typeof(evidence) = 'object'),
    CONSTRAINT company_workflow_definition_promotion_actor_check
        CHECK (length(btrim(created_by)) > 0),
    UNIQUE (version_id, sequence)
);

CREATE INDEX company_workflow_definition_promotion_latest_idx
    ON company_workflow_definition_promotion_events(version_id, sequence DESC);

CREATE OR REPLACE FUNCTION company_workflow_definition_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'workflow definitions are not deletable; archive instead'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.slug IS DISTINCT FROM OLD.slug
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.created_by IS DISTINCT FROM OLD.created_by THEN
        RAISE EXCEPTION 'workflow definition identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF OLD.archived_at IS NOT NULL THEN
        RAISE EXCEPTION 'archived workflow definitions are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.archived_at IS NULL OR NEW.archived_by IS NULL THEN
        RAISE EXCEPTION 'the only workflow definition transition is active to archived'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_definition_identity_guard_trg
    BEFORE UPDATE OR DELETE ON company_workflow_definitions
    FOR EACH ROW EXECUTE FUNCTION company_workflow_definition_identity_guard();

CREATE OR REPLACE FUNCTION company_workflow_definition_version_insert_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    parent_archived_at TIMESTAMPTZ;
BEGIN
    SELECT archived_at
      INTO parent_archived_at
      FROM company_workflow_definitions
     WHERE company_id = NEW.company_id AND id = NEW.definition_id
     FOR KEY SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow definition does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF parent_archived_at IS NOT NULL THEN
        RAISE EXCEPTION 'archived workflow definitions cannot receive new versions'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_definition_version_insert_guard_trg
    BEFORE INSERT ON company_workflow_definition_versions
    FOR EACH ROW EXECUTE FUNCTION company_workflow_definition_version_insert_guard();

CREATE OR REPLACE FUNCTION company_workflow_definition_promotion_transition_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_status TEXT;
    current_sequence INTEGER;
BEGIN
    -- The immutable version row is the per-version serialization point. This
    -- makes two concurrent promotion attempts observe one ordered event stream.
    PERFORM id
      FROM company_workflow_definition_versions
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.definition_id
       AND id = NEW.version_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow definition version does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT status, sequence
      INTO current_status, current_sequence
      FROM company_workflow_definition_promotion_events
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.definition_id
       AND version_id = NEW.version_id
     ORDER BY sequence DESC
     LIMIT 1;

    IF current_status IS NULL THEN
        IF NEW.status <> 'draft' THEN
            RAISE EXCEPTION 'the first workflow promotion event must be draft'
                USING ERRCODE = 'check_violation';
        END IF;
        NEW.sequence := 1;
    ELSIF NOT (
        (current_status = 'draft' AND NEW.status = 'candidate')
        OR (current_status = 'candidate' AND NEW.status IN ('promoted', 'deprecated'))
        OR (current_status = 'promoted' AND NEW.status = 'deprecated')
    ) THEN
        RAISE EXCEPTION 'invalid workflow promotion transition from % to %',
            current_status, NEW.status
            USING ERRCODE = 'check_violation';
    ELSE
        NEW.sequence := current_sequence + 1;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_definition_promotion_transition_guard_trg
    BEFORE INSERT ON company_workflow_definition_promotion_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_definition_promotion_transition_guard();

CREATE OR REPLACE FUNCTION company_workflow_registry_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only', TG_TABLE_NAME
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_workflow_definition_versions_immutable_trg
    BEFORE UPDATE OR DELETE ON company_workflow_definition_versions
    FOR EACH ROW EXECUTE FUNCTION company_workflow_registry_immutable_guard();
CREATE TRIGGER company_workflow_definition_promotion_events_immutable_trg
    BEFORE UPDATE OR DELETE ON company_workflow_definition_promotion_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_registry_immutable_guard();

ALTER TABLE company_workflow_definitions ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_workflow_definition_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_workflow_definition_promotion_events ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON company_workflow_definitions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_workflow_definition_versions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_workflow_definition_promotion_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON company_workflow_definitions TO hsm_company_runtime;
        GRANT SELECT, INSERT ON company_workflow_definition_versions TO hsm_company_runtime;
        GRANT SELECT, INSERT ON company_workflow_definition_promotion_events TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_workflow_definitions TO hsm_company_readonly;
        GRANT SELECT ON company_workflow_definition_versions TO hsm_company_readonly;
        GRANT SELECT ON company_workflow_definition_promotion_events TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_workflow_definitions IS
    'Tenant-scoped workflow identities. Archive is one-way; execution authority remains in canonical Company OS tasks and runs.';
COMMENT ON TABLE company_workflow_definition_versions IS
    'Immutable authored source and validated hsm.company_os.workflow_definition.v2 IR, pinned by source and definition hashes.';
COMMENT ON TABLE company_workflow_definition_promotion_events IS
    'Append-only promotion evidence for immutable workflow definition versions.';
