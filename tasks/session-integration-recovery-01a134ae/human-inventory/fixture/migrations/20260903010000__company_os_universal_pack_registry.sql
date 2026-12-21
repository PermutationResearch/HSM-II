-- Durable registry for provider-neutral Company OS packs.
--
-- A manifest version is immutable and descriptive. The binding is the only
-- mutable rollout projection. Pack data never grants authority: the runtime
-- still derives identity, connector availability, data scopes, and policy
-- from the authenticated Company OS host.

CREATE TABLE IF NOT EXISTS public.company_os_pack_versions (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    pack_id         TEXT NOT NULL,
    pack_version    TEXT NOT NULL,
    manifest        JSONB NOT NULL,
    manifest_digest TEXT NOT NULL,
    content         JSONB NOT NULL DEFAULT '{}'::jsonb,
    published_by    TEXT NOT NULL,
    published_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_os_pack_version_id_check
        CHECK (pack_id ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}$'),
    CONSTRAINT company_os_pack_version_semver_check
        CHECK (pack_version ~ '^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?$'),
    CONSTRAINT company_os_pack_version_manifest_schema_check
        CHECK (manifest ->> 'schema' = 'hsm.company_os.pack_manifest.v1'),
    CONSTRAINT company_os_pack_version_manifest_identity_check
        CHECK (manifest ->> 'id' = pack_id AND manifest ->> 'version' = pack_version),
    CONSTRAINT company_os_pack_version_manifest_digest_check
        CHECK (manifest_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_os_pack_version_manifest_size_check
        CHECK (octet_length(manifest::text) <= 262144),
    CONSTRAINT company_os_pack_version_content_check
        CHECK (jsonb_typeof(content) = 'object' AND octet_length(content::text) <= 2097152),
    CONSTRAINT company_os_pack_version_publisher_check
        CHECK (length(btrim(published_by)) > 0 AND octet_length(published_by) <= 200),
    UNIQUE (company_id, id),
    UNIQUE (company_id, pack_id, pack_version)
);

CREATE INDEX IF NOT EXISTS company_os_pack_versions_company_idx
    ON public.company_os_pack_versions(company_id, pack_id, pack_version DESC);

CREATE TABLE IF NOT EXISTS public.company_os_pack_bindings (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    pack_version_id UUID NOT NULL,
    active          BOOLEAN NOT NULL DEFAULT TRUE,
    priority        INTEGER NOT NULL DEFAULT 0,
    installed_by    TEXT NOT NULL,
    installed_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_os_pack_binding_priority_check
        CHECK (priority BETWEEN -1000000 AND 1000000),
    CONSTRAINT company_os_pack_binding_installer_check
        CHECK (length(btrim(installed_by)) > 0 AND octet_length(installed_by) <= 200),
    CONSTRAINT company_os_pack_binding_pack_fk
        FOREIGN KEY (company_id, pack_version_id)
        REFERENCES public.company_os_pack_versions(company_id, id)
        ON DELETE CASCADE,
    UNIQUE (company_id, pack_version_id)
);

CREATE INDEX IF NOT EXISTS company_os_pack_bindings_active_idx
    ON public.company_os_pack_bindings(company_id, active, priority DESC, updated_at DESC);

CREATE OR REPLACE FUNCTION public.company_os_pack_versions_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion cascades through the tenant-owned registry. Permit
    -- that referential cleanup while refusing every direct mutation.
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_os_pack_versions is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_os_pack_versions_immutable_trg
    ON public.company_os_pack_versions;
CREATE TRIGGER company_os_pack_versions_immutable_trg
    BEFORE UPDATE OR DELETE ON public.company_os_pack_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_os_pack_versions_immutable_guard();

CREATE OR REPLACE FUNCTION public.company_os_pack_bindings_touch_updated_at()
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

DROP TRIGGER IF EXISTS company_os_pack_bindings_touch_updated_at_trg
    ON public.company_os_pack_bindings;
CREATE TRIGGER company_os_pack_bindings_touch_updated_at_trg
    BEFORE UPDATE ON public.company_os_pack_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_os_pack_bindings_touch_updated_at();

ALTER TABLE public.company_os_pack_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_pack_bindings ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS company_isolation ON public.company_os_pack_versions;
CREATE POLICY company_isolation ON public.company_os_pack_versions
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

DROP POLICY IF EXISTS company_isolation ON public.company_os_pack_bindings;
CREATE POLICY company_isolation ON public.company_os_pack_bindings
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_os_pack_versions, public.company_os_pack_bindings FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_os_pack_versions TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_os_pack_bindings TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_os_pack_versions TO hsm_company_readonly;
        GRANT SELECT ON public.company_os_pack_bindings TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_os_pack_versions, public.company_os_pack_bindings TO hsm_admin;
    END IF;
END
$do$;

COMMENT ON TABLE public.company_os_pack_versions IS
    'Immutable tenant-scoped Company OS pack manifests and bounded redacted content; descriptive only.';
COMMENT ON TABLE public.company_os_pack_bindings IS
    'Mutable tenant-scoped activation and precedence for installed Company OS pack versions.';
