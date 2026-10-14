-- Executor discovery is company-scoped metadata. Execution grants are bound
-- to one exact bot/run lease and are immutable once that lease is activated.

ALTER TABLE public.company_worker_environment_leases
    ADD COLUMN browser_capability_profile JSONB;
ALTER TABLE public.company_worker_environment_leases
    ADD CONSTRAINT company_worker_environment_lease_browser_profile_ck CHECK (
        browser_capability_profile IS NULL OR
        (jsonb_typeof(browser_capability_profile) = 'object'
         AND octet_length(browser_capability_profile::text) <= 8192)
    );

CREATE TABLE public.company_worker_environment_lease_tool_grants (
    company_id UUID NOT NULL,
    lease_id UUID NOT NULL,
    tool_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, lease_id, tool_key),
    FOREIGN KEY (company_id, lease_id)
        REFERENCES public.company_worker_environment_leases(company_id, lease_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_worker_environment_lease_tool_grant_key_ck CHECK (
        btrim(tool_key) <> '' AND length(tool_key) <= 256
    )
);

ALTER TABLE public.company_worker_environment_lease_tool_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_worker_environment_lease_tool_grants FORCE ROW LEVEL SECURITY;
CREATE POLICY company_worker_environment_lease_tool_grants_tenant_isolation
    ON public.company_worker_environment_lease_tool_grants
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_tool_grant_direct_dml_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF current_user NOT IN ('hsm_company_migration_owner', 'hsm_admin') THEN
        RAISE EXCEPTION 'worker environment tool grants are writable only through their guarded routine'
            USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_tool_grant_direct_dml_guard() FROM PUBLIC;
CREATE TRIGGER company_worker_environment_lease_tool_grant_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON public.company_worker_environment_lease_tool_grants
    FOR EACH ROW EXECUTE FUNCTION public.company_worker_environment_lease_tool_grant_direct_dml_guard();

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_set_tool_grants(
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID,
    p_lease_id UUID,
    p_tool_allowlist_digest TEXT,
    p_tool_keys JSONB
) RETURNS UUID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_lease public.company_worker_environment_leases%ROWTYPE;
    v_key_count BIGINT;
    v_expected_digest TEXT;
BEGIN
    IF p_company_id IS NULL OR p_company_id IS DISTINCT FROM public.app_current_company_id()
       OR p_company_agent_id IS NULL OR p_task_id IS NULL OR p_run_id IS NULL
       OR p_dispatch_generation IS NULL OR p_lease_id IS NULL
       OR p_tool_allowlist_digest IS NULL
       OR p_tool_allowlist_digest !~ '^sha256:[0-9a-f]{64}$'
       OR jsonb_typeof(p_tool_keys) IS DISTINCT FROM 'array'
       OR jsonb_array_length(p_tool_keys) > 512
       OR EXISTS (
            SELECT 1 FROM jsonb_array_elements(p_tool_keys) AS item(value)
             WHERE jsonb_typeof(item.value) <> 'string'
                OR btrim(item.value #>> '{}') = ''
                OR length(item.value #>> '{}') > 256
                OR (item.value #>> '{}') !~ '^[A-Za-z0-9_.:-]+$'
       ) THEN
        RAISE EXCEPTION 'worker environment tool grant contract is invalid' USING ERRCODE = '42501';
    END IF;

    SELECT * INTO v_lease
      FROM public.company_worker_environment_leases
     WHERE lease_id = p_lease_id AND company_id = p_company_id
       AND company_agent_id = p_company_agent_id AND task_id = p_task_id
       AND run_id = p_run_id AND dispatch_generation = p_dispatch_generation
     FOR UPDATE;
    IF NOT FOUND OR v_lease.state <> 'provisioning'
       OR v_lease.tool_allowlist_digest IS DISTINCT FROM p_tool_allowlist_digest THEN
        RAISE EXCEPTION 'tool grants require the exact provisioning lease and admitted digest'
            USING ERRCODE = '42501';
    END IF;

    SELECT count(*) INTO v_key_count
      FROM jsonb_array_elements_text(p_tool_keys) AS item(tool_key);
    IF v_key_count <> (SELECT count(DISTINCT item.tool_key)
                         FROM jsonb_array_elements_text(p_tool_keys) AS item(tool_key)) THEN
        RAISE EXCEPTION 'worker environment tool grant keys must be unique';
    END IF;

    SELECT 'sha256:' || encode(digest(convert_to(
               '[' || COALESCE(string_agg('"' || item.tool_key || '"', ',' ORDER BY item.tool_key COLLATE "C"), '') || ']'
           , 'UTF8'), 'sha256'), 'hex')
      INTO v_expected_digest
      FROM jsonb_array_elements_text(p_tool_keys) AS item(tool_key);
    IF v_expected_digest IS DISTINCT FROM p_tool_allowlist_digest THEN
        RAISE EXCEPTION 'worker environment tool keys do not match the admitted digest'
            USING ERRCODE = '42501';
    END IF;

    DELETE FROM public.company_worker_environment_lease_tool_grants
     WHERE company_id = p_company_id AND lease_id = p_lease_id;
    INSERT INTO public.company_worker_environment_lease_tool_grants(company_id, lease_id, tool_key)
    SELECT p_company_id, p_lease_id, item.tool_key
      FROM jsonb_array_elements_text(p_tool_keys) AS item(tool_key);
    RETURN p_lease_id;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_set_browser_profile(
    p_company_id UUID,
    p_company_agent_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_dispatch_generation UUID,
    p_lease_id UUID,
    p_browser_profile JSONB
) RETURNS VOID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_company_id IS NULL OR p_company_id IS DISTINCT FROM public.app_current_company_id()
       OR p_company_agent_id IS NULL OR p_task_id IS NULL OR p_run_id IS NULL
       OR p_dispatch_generation IS NULL OR p_lease_id IS NULL
       OR jsonb_typeof(p_browser_profile) IS DISTINCT FROM 'object'
       OR octet_length(p_browser_profile::text) > 8192 THEN
        RAISE EXCEPTION 'worker environment browser capability profile is invalid'
            USING ERRCODE = '42501';
    END IF;
    IF EXISTS (
        SELECT 1 FROM jsonb_object_keys(p_browser_profile) AS item(key)
         WHERE item.key NOT IN (
             'ephemeral', 'long_lived_authenticated_state', 'video', 'webgl',
             'bot_challenge_tls', 'provider'
         )
    ) OR EXISTS (
        SELECT 1 FROM jsonb_each(p_browser_profile) AS item(key, value)
         WHERE (item.key = 'provider' AND jsonb_typeof(item.value) <> 'string')
            OR (item.key <> 'provider' AND jsonb_typeof(item.value) <> 'boolean')
    ) THEN
        RAISE EXCEPTION 'browser capability profile contains an unsupported field or value'
            USING ERRCODE = '42501';
    END IF;
    UPDATE public.company_worker_environment_leases
       SET browser_capability_profile = p_browser_profile,
           updated_at = clock_timestamp(), heartbeat_at = clock_timestamp()
     WHERE company_id=p_company_id AND company_agent_id=p_company_agent_id
       AND task_id=p_task_id AND run_id=p_run_id
       AND dispatch_generation=p_dispatch_generation AND lease_id=p_lease_id
       AND state='provisioning' AND browser_provider IS NOT NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'browser capability profile requires the exact provisioning lease'
            USING ERRCODE = '42501';
    END IF;
END;
$$;

ALTER FUNCTION public.company_worker_environment_lease_tool_grant_direct_dml_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_worker_environment_lease_set_tool_grants(
    UUID, UUID, UUID, UUID, UUID, UUID, TEXT, JSONB
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_worker_environment_lease_set_browser_profile(
    UUID, UUID, UUID, UUID, UUID, UUID, JSONB
) OWNER TO hsm_company_migration_owner;
GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_worker_environment_lease_tool_grants
    TO hsm_company_migration_owner;
GRANT SELECT ON public.company_worker_environment_leases TO hsm_company_migration_owner;
GRANT UPDATE (browser_capability_profile, updated_at, heartbeat_at)
    ON public.company_worker_environment_leases TO hsm_company_migration_owner;
REVOKE ALL ON public.company_worker_environment_lease_tool_grants FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_set_tool_grants(
    UUID, UUID, UUID, UUID, UUID, UUID, TEXT, JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_worker_environment_lease_set_browser_profile(
    UUID, UUID, UUID, UUID, UUID, UUID, JSONB
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_worker_environment_lease_set_tool_grants(
            UUID, UUID, UUID, UUID, UUID, UUID, TEXT, JSONB
        ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_worker_environment_lease_set_browser_profile(
            UUID, UUID, UUID, UUID, UUID, UUID, JSONB
        ) TO hsm_company_runtime;
        GRANT SELECT ON public.company_worker_environment_lease_tool_grants TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_worker_environment_lease_tool_grants TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON public.company_worker_environment_lease_tool_grants TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_worker_environment_lease_tool_grants TO hsm_admin;
    END IF;
END
$$;
