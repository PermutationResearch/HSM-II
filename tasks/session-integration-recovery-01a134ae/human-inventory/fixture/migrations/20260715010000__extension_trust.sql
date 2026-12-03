-- Extension manifest and trust lifecycle (runtime program Phase E, Task 16).
--
-- Installation NEVER grants authority: rows are created `staged` and must pass
-- operator review + acknowledgement to become `trusted`. Identity
-- (extension_id, version, manifest_hash) is immutable once written; requested
-- and granted capabilities are stored separately; kill switches exist at
-- global/company/extension/version/run scope; every status change bumps a
-- generation epoch that invokers must present.

CREATE TABLE IF NOT EXISTS company_extensions (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_id            TEXT NOT NULL,
    version                 TEXT NOT NULL,
    manifest_hash           TEXT NOT NULL,
    publisher               TEXT NOT NULL,
    signer                  TEXT,
    signature               TEXT,
    provenance              JSONB NOT NULL DEFAULT '{}'::jsonb,
    requested_capabilities  JSONB NOT NULL DEFAULT '[]'::jsonb,
    granted_capabilities    JSONB NOT NULL DEFAULT '[]'::jsonb,
    status                  TEXT NOT NULL DEFAULT 'staged',
    acknowledged_by         TEXT,
    acknowledged_at         TIMESTAMPTZ,
    generation_epoch        BIGINT NOT NULL DEFAULT 0,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_extensions_status_chk CHECK (
        status IN ('staged', 'reviewed', 'trusted', 'quarantined', 'disabled', 'revoked')
    ),
    CONSTRAINT company_extensions_nonempty_chk CHECK (
        btrim(extension_id) <> '' AND btrim(version) <> '' AND btrim(manifest_hash) <> ''
    ),
    -- Trusted requires an operator acknowledgement on record.
    CONSTRAINT company_extensions_trust_ack_chk CHECK (
        status <> 'trusted' OR (acknowledged_by IS NOT NULL AND acknowledged_at IS NOT NULL)
    ),
    CONSTRAINT uq_company_extensions_identity UNIQUE (company_id, extension_id, version)
);

CREATE INDEX IF NOT EXISTS idx_company_extensions_status
    ON company_extensions (company_id, status);

-- Identity immutability: extension_id/version/manifest_hash never change.
CREATE OR REPLACE FUNCTION company_extensions_identity_immutable()
RETURNS TRIGGER AS $$
BEGIN
    IF NEW.extension_id <> OLD.extension_id
       OR NEW.version <> OLD.version
       OR NEW.manifest_hash <> OLD.manifest_hash THEN
        RAISE EXCEPTION 'extension identity (id/version/manifest_hash) is immutable';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_extensions_identity_immutable ON company_extensions;
CREATE TRIGGER trg_company_extensions_identity_immutable
    BEFORE UPDATE ON company_extensions
    FOR EACH ROW
    EXECUTE FUNCTION company_extensions_identity_immutable();

-- Kill switches. company_id NULL = global scope.
CREATE TABLE IF NOT EXISTS company_extension_kill_switches (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID REFERENCES companies(id) ON DELETE CASCADE,
    scope         TEXT NOT NULL,
    extension_id  TEXT,
    version       TEXT,
    run_id        UUID,
    reason        TEXT NOT NULL,
    active        BOOLEAN NOT NULL DEFAULT TRUE,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_extension_kill_switch_scope_chk CHECK (
        scope IN ('global', 'company', 'extension', 'version', 'run')
    ),
    -- Each scope names exactly the identifiers it needs.
    CONSTRAINT company_extension_kill_switch_shape_chk CHECK (
        (scope = 'global' AND company_id IS NULL AND extension_id IS NULL AND version IS NULL AND run_id IS NULL)
        OR (scope = 'company' AND company_id IS NOT NULL AND extension_id IS NULL AND version IS NULL AND run_id IS NULL)
        OR (scope = 'extension' AND company_id IS NOT NULL AND extension_id IS NOT NULL AND version IS NULL AND run_id IS NULL)
        OR (scope = 'version' AND company_id IS NOT NULL AND extension_id IS NOT NULL AND version IS NOT NULL AND run_id IS NULL)
        OR (scope = 'run' AND company_id IS NOT NULL AND run_id IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_company_extension_kill_switches_active
    ON company_extension_kill_switches (scope, active);

-- Drift guard: the immutability trigger and identity uniqueness must exist.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'company_extensions'::regclass
          AND tgname = 'trg_company_extensions_identity_immutable'
    ) THEN
        RAISE EXCEPTION 'company_extensions identity-immutability trigger is missing';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid = 'company_extensions'::regclass
          AND conname = 'uq_company_extensions_identity'
    ) THEN
        RAISE EXCEPTION 'company_extensions identity uniqueness is missing';
    END IF;
END;
$$;
