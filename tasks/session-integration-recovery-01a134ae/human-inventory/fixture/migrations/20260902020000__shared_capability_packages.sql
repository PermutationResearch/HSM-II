-- Immutable, tenant-scoped composition metadata for sharing one governed
-- Company Skill + optional Workflow Definition with every active agent.
-- The package is not an execution engine: the existing skill/workflow
-- registries remain authoritative and are re-checked at worker admission.

CREATE TABLE company_shared_package_versions (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    slug            TEXT NOT NULL,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    version         INTEGER NOT NULL,
    manifest        JSONB NOT NULL,
    manifest_hash   TEXT NOT NULL,
    published_by    TEXT NOT NULL,
    published_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_shared_package_slug_check
        CHECK (slug ~ '^[a-z0-9](?:[a-z0-9-]{0,126}[a-z0-9])?$'),
    CONSTRAINT company_shared_package_name_check
        CHECK (length(btrim(name)) > 0 AND octet_length(name) <= 200),
    CONSTRAINT company_shared_package_version_check CHECK (version > 0),
    CONSTRAINT company_shared_package_manifest_check
        CHECK (manifest ->> 'schema' = 'hsm.company_os.shared_capability_package.v1'),
    CONSTRAINT company_shared_package_manifest_hash_check
        CHECK (manifest_hash ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_shared_package_publisher_check
        CHECK (length(btrim(published_by)) > 0 AND octet_length(published_by) <= 200),
    UNIQUE (company_id, slug, version),
    UNIQUE (company_id, id)
);

CREATE INDEX company_shared_package_versions_company_idx
    ON company_shared_package_versions(company_id, slug, version DESC);

-- A binding is the mutable rollout projection. One enabled company binding is
-- allowed at a time; changing it is serialized by the Company OS authority
-- lock and leaves a governed receipt.
CREATE TABLE company_shared_package_bindings (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    package_version_id  UUID NOT NULL,
    scope               TEXT NOT NULL DEFAULT 'company',
    enabled             BOOLEAN NOT NULL DEFAULT TRUE,
    installed_by        TEXT NOT NULL,
    installed_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_shared_package_binding_scope_check
        CHECK (scope = 'company'),
    CONSTRAINT company_shared_package_binding_installer_check
        CHECK (length(btrim(installed_by)) > 0 AND octet_length(installed_by) <= 200),
    CONSTRAINT company_shared_package_binding_package_fk
        FOREIGN KEY (company_id, package_version_id)
        REFERENCES company_shared_package_versions(company_id, id),
    UNIQUE (company_id, package_version_id)
);

CREATE UNIQUE INDEX company_shared_package_one_enabled_idx
    ON company_shared_package_bindings(company_id)
    WHERE enabled;

CREATE INDEX company_shared_package_bindings_company_idx
    ON company_shared_package_bindings(company_id, updated_at DESC);

CREATE OR REPLACE FUNCTION company_shared_package_versions_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion cascades through the tenant-owned catalog. Permit that
    -- referential cleanup while refusing every direct package mutation.
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_shared_package_versions is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_shared_package_versions_immutable_trg
    BEFORE UPDATE OR DELETE ON company_shared_package_versions
    FOR EACH ROW EXECUTE FUNCTION company_shared_package_versions_immutable_guard();

CREATE OR REPLACE FUNCTION company_shared_package_bindings_touch_updated_at()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    NEW.updated_at := clock_timestamp();
    RETURN NEW;
END
$$;

CREATE TRIGGER company_shared_package_bindings_touch_updated_at_trg
    BEFORE UPDATE ON company_shared_package_bindings
    FOR EACH ROW EXECUTE FUNCTION company_shared_package_bindings_touch_updated_at();

ALTER TABLE company_shared_package_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_shared_package_bindings ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON company_shared_package_versions
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_shared_package_bindings
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON company_shared_package_versions TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON company_shared_package_bindings TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_shared_package_versions TO hsm_company_readonly;
        GRANT SELECT ON company_shared_package_bindings TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_shared_package_versions IS
    'Immutable tenant-scoped composition of exact governed skill/workflow identities; no execution authority.';
COMMENT ON TABLE company_shared_package_bindings IS
    'Company-wide rollout projection for a shared capability package; enabled state is governed and receipt-backed.';
