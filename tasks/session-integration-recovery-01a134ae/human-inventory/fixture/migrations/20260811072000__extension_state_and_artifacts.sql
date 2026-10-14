-- Namespaced extension state and artifact pointers.
--
-- Extensions never receive direct Postgres or filesystem access. The host uses
-- the tables below only after re-checking the database-bound capability token,
-- trust generation, tenant scope, kill switches, and a CAS precondition.
-- `company_blob_artifacts` remains the blob/object-store index; this migration
-- adds the extension-owned namespace and provenance projection on top of it.

CREATE TABLE IF NOT EXISTS company_extension_state (
    company_id         UUID NOT NULL,
    extension_id       TEXT NOT NULL,
    namespace          TEXT NOT NULL,
    state_key          TEXT NOT NULL,
    extension_row_id   UUID NOT NULL,
    extension_version  TEXT NOT NULL,
    value              JSONB NOT NULL DEFAULT 'null'::jsonb,
    value_version      BIGINT NOT NULL DEFAULT 1,
    value_digest       TEXT NOT NULL,
    deleted_at         TIMESTAMPTZ,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, extension_id, namespace, state_key),
    CONSTRAINT company_extension_state_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_state_identity_chk CHECK (
        btrim(extension_id) <> ''
        AND btrim(extension_version) <> ''
        AND btrim(namespace) <> ''
        AND btrim(state_key) <> ''
        AND length(namespace) <= 128
        AND length(state_key) <= 256
        AND namespace ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND state_key ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
    ),
    CONSTRAINT company_extension_state_version_chk CHECK (value_version >= 1),
    CONSTRAINT company_extension_state_digest_chk CHECK (
        value_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
    )
);

CREATE INDEX IF NOT EXISTS idx_company_extension_state_namespace
    ON company_extension_state (company_id, extension_id, namespace, updated_at DESC);

-- CAS writes are the only supported update shape: a successful write advances
-- exactly one version and cannot rewrite the stable namespace identity.
CREATE OR REPLACE FUNCTION company_extension_state_enforce_cas_update()
RETURNS TRIGGER AS $$
BEGIN
    IF NEW.company_id <> OLD.company_id
       OR NEW.extension_id <> OLD.extension_id
       OR NEW.namespace <> OLD.namespace
       OR NEW.state_key <> OLD.state_key
       OR NEW.created_at <> OLD.created_at THEN
        RAISE EXCEPTION 'extension state namespace identity is immutable';
    END IF;
    IF NEW.value_version <> OLD.value_version + 1 THEN
        RAISE EXCEPTION 'extension state CAS version must advance by exactly one';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_extension_state_enforce_cas_update
    ON company_extension_state;
CREATE TRIGGER trg_company_extension_state_enforce_cas_update
    BEFORE UPDATE ON company_extension_state
    FOR EACH ROW
    EXECUTE FUNCTION company_extension_state_enforce_cas_update();

-- A pointer to the existing object-store index. The bytes remain outside
-- Postgres; digest, media type, size, and provenance stay tenant-scoped here.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_blob_artifacts_id_company
    ON company_blob_artifacts (id, company_id);

-- `governance_events` is an auto-updatable retention view by this migration;
-- receipt references must target its append-only base table and retain the
-- tenant component even though `id` is globally unique today.
CREATE UNIQUE INDEX IF NOT EXISTS uq_governance_events_stored_company_id_id
    ON governance_events_stored (company_id, id);

CREATE TABLE IF NOT EXISTS company_extension_artifacts (
    artifact_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL,
    extension_id      TEXT NOT NULL,
    namespace         TEXT NOT NULL,
    artifact_name     TEXT NOT NULL,
    extension_row_id  UUID NOT NULL,
    extension_version TEXT NOT NULL,
    blob_artifact_id  UUID NOT NULL,
    media_type        TEXT NOT NULL,
    content_digest    TEXT NOT NULL,
    size_bytes        BIGINT NOT NULL,
    metadata          JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at        TIMESTAMPTZ,
    deletion_receipt_id UUID,
    CONSTRAINT company_extension_artifacts_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_artifacts_blob_fk
        FOREIGN KEY (blob_artifact_id, company_id)
        REFERENCES company_blob_artifacts(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_artifacts_deletion_receipt_fk
        FOREIGN KEY (company_id, deletion_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_artifacts_identity_chk CHECK (
        btrim(extension_id) <> ''
        AND btrim(extension_version) <> ''
        AND btrim(namespace) <> ''
        AND btrim(artifact_name) <> ''
        AND length(namespace) <= 128
        AND length(artifact_name) <= 256
        AND namespace ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND artifact_name ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
    ),
    CONSTRAINT company_extension_artifacts_digest_chk CHECK (
        content_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
    ),
    CONSTRAINT company_extension_artifacts_size_chk CHECK (size_bytes >= 0),
    CONSTRAINT company_extension_artifacts_metadata_chk CHECK (
        jsonb_typeof(metadata) = 'object'
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_extension_artifacts_digest
    ON company_extension_artifacts (company_id, extension_id, namespace, content_digest)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_company_extension_artifacts_namespace
    ON company_extension_artifacts (company_id, extension_id, namespace, created_at DESC);

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM pg_trigger
         WHERE tgrelid = 'company_extension_state'::regclass
           AND tgname = 'trg_company_extension_state_enforce_cas_update'
    ) THEN
        RAISE EXCEPTION 'extension state CAS trigger is missing';
    END IF;
END;
$$;

REVOKE ALL ON company_extension_state, company_extension_artifacts FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_state,
    company_extension_artifacts TO hsm_company_runtime;
GRANT ALL ON company_extension_state, company_extension_artifacts TO hsm_admin;
REVOKE ALL ON FUNCTION company_extension_state_enforce_cas_update() FROM PUBLIC;
