-- Authenticated host reports remain observations, never execution authority.
CREATE TABLE public.company_macos_host_credentials (
    id UUID PRIMARY KEY CHECK (id <> '00000000-0000-0000-0000-000000000000'),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL CHECK (workspace_id <> '00000000-0000-0000-0000-000000000000'),
    host_id UUID NOT NULL CHECK (host_id <> '00000000-0000-0000-0000-000000000000'),
    token_hash TEXT NOT NULL CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    created_by TEXT NOT NULL CHECK (length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    UNIQUE (company_id, token_hash),
    UNIQUE (company_id, id),
    UNIQUE (company_id, workspace_id, host_id, id),
    CHECK (expires_at > created_at AND expires_at <= created_at + INTERVAL '1 hour')
);

CREATE TABLE public.company_macos_host_revocations (
    company_id UUID NOT NULL,
    credential_id UUID NOT NULL,
    created_by TEXT NOT NULL CHECK (length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, credential_id),
    FOREIGN KEY (company_id, credential_id)
        REFERENCES public.company_macos_host_credentials(company_id, id) ON DELETE CASCADE
);

CREATE TABLE public.company_macos_host_acknowledgements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    workspace_id UUID NOT NULL,
    host_id UUID NOT NULL,
    credential_id UUID NOT NULL,
    request_id UUID NOT NULL CHECK (request_id <> '00000000-0000-0000-0000-000000000000'),
    body_digest TEXT NOT NULL CHECK (body_digest ~ '^[0-9a-f]{64}$'),
    acknowledgement JSONB NOT NULL CHECK (jsonb_typeof(acknowledgement)='object'),
    received_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, credential_id, request_id),
    FOREIGN KEY (company_id, workspace_id, host_id, credential_id)
        REFERENCES public.company_macos_host_credentials(company_id, workspace_id, host_id, id) ON DELETE CASCADE,
    CHECK ((acknowledgement->'scope'->>'company_id') IS NOT DISTINCT FROM company_id::TEXT),
    CHECK ((acknowledgement->'scope'->>'workspace_id') IS NOT DISTINCT FROM workspace_id::TEXT),
    CHECK ((acknowledgement->'scope'->>'host_id') IS NOT DISTINCT FROM host_id::TEXT)
);
CREATE INDEX company_macos_host_ack_latest_idx ON public.company_macos_host_acknowledgements
    (company_id, workspace_id, host_id, received_at DESC, id DESC);

CREATE TABLE public.company_macos_host_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    workspace_id UUID NOT NULL,
    host_id UUID NOT NULL,
    credential_id UUID NOT NULL,
    event_id UUID NOT NULL CHECK (event_id <> '00000000-0000-0000-0000-000000000000'),
    body_digest TEXT NOT NULL CHECK (body_digest ~ '^[0-9a-f]{64}$'),
    event JSONB NOT NULL CHECK (jsonb_typeof(event)='object'),
    received_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, workspace_id, host_id, event_id),
    FOREIGN KEY (company_id, workspace_id, host_id, credential_id)
        REFERENCES public.company_macos_host_credentials(company_id, workspace_id, host_id, id) ON DELETE CASCADE,
    CHECK ((event->>'event_id') IS NOT DISTINCT FROM event_id::TEXT)
);
CREATE INDEX company_macos_host_event_latest_idx ON public.company_macos_host_events
    (company_id, received_at DESC, id DESC);

CREATE FUNCTION public.company_macos_host_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND (pg_trigger_depth()>1 OR NOT EXISTS(
        SELECT 1 FROM public.companies WHERE id=OLD.company_id
    )) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'Mac host credentials and reports are append-only' USING ERRCODE='check_violation';
END
$$;

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY['company_macos_host_credentials','company_macos_host_revocations',
        'company_macos_host_acknowledgements','company_macos_host_events'] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',table_name);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',table_name);
        EXECUTE format('CREATE POLICY tenant_isolation ON public.%I USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id())',table_name);
        EXECUTE format('CREATE TRIGGER append_only BEFORE UPDATE OR DELETE ON public.%I FOR EACH ROW EXECUTE FUNCTION public.company_macos_host_forbid_mutation()',table_name);
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',table_name);
        IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
            EXECUTE format('REVOKE ALL ON public.%I FROM hsm_company_runtime',table_name);
            EXECUTE format('GRANT SELECT,INSERT ON public.%I TO hsm_company_runtime',table_name);
        END IF;
        IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
            EXECUTE format('REVOKE ALL ON public.%I FROM hsm_company_readonly',table_name);
            IF table_name='company_macos_host_credentials' THEN
                GRANT SELECT(id,company_id,workspace_id,host_id,created_at,expires_at)
                    ON public.company_macos_host_credentials TO hsm_company_readonly;
            ELSE
                EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly',table_name);
            END IF;
        END IF;
    END LOOP;
END
$$;
