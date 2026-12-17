-- Durable Company OS consent authority. Opaque OAuth credentials are hash-only.
-- Global human/device status has no company scope. Private epochs avoid
-- cross-tenant grant writes from a NOBYPASSRLS migration owner.
CREATE TABLE public.company_outside_agent_root_epochs (
    root_kind TEXT NOT NULL CHECK(root_kind IN ('human','device')),
    root_id UUID NOT NULL,
    epoch BIGINT NOT NULL DEFAULT 1 CHECK(epoch>0),
    PRIMARY KEY(root_kind,root_id)
);
REVOKE ALL ON public.company_outside_agent_root_epochs FROM PUBLIC;
INSERT INTO public.company_outside_agent_root_epochs(root_kind,root_id)
    SELECT 'human',id FROM public.human_identities
    UNION ALL SELECT 'device',id FROM public.human_devices;
CREATE FUNCTION public.company_outside_agent_global_epoch()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        INSERT INTO public.company_outside_agent_root_epochs(root_kind,root_id)
        VALUES(CASE WHEN TG_TABLE_NAME='human_identities' THEN 'human' ELSE 'device' END,NEW.id)
        ON CONFLICT DO NOTHING;
    ELSIF NEW.status IS DISTINCT FROM OLD.status THEN
        INSERT INTO public.company_outside_agent_root_epochs(root_kind,root_id,epoch)
        VALUES(CASE WHEN TG_TABLE_NAME='human_identities' THEN 'human' ELSE 'device' END,NEW.id,2)
        ON CONFLICT(root_kind,root_id) DO UPDATE SET epoch=company_outside_agent_root_epochs.epoch+1;
    END IF;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION public.company_outside_agent_global_epoch() FROM PUBLIC;
CREATE TRIGGER outside_agent_identity_epoch AFTER INSERT OR UPDATE OF status ON public.human_identities
    FOR EACH ROW EXECUTE FUNCTION public.company_outside_agent_global_epoch();
CREATE TRIGGER outside_agent_device_epoch AFTER INSERT OR UPDATE OF status ON public.human_devices
    FOR EACH ROW EXECUTE FUNCTION public.company_outside_agent_global_epoch();
CREATE TABLE public.company_outside_agent_clients (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    bridge_identity TEXT NOT NULL,
    client_name TEXT NOT NULL CHECK (octet_length(client_name) BETWEEN 1 AND 128),
    redirect_uris TEXT[] NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 8),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX outside_agent_clients_company ON public.company_outside_agent_clients(company_id,bridge_identity);
CREATE TABLE public.company_outside_agent_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    bridge_identity TEXT NOT NULL,
    client_id TEXT NOT NULL CHECK (octet_length(client_id) BETWEEN 1 AND 2048),
    client_name TEXT NOT NULL CHECK (octet_length(client_name) BETWEEN 1 AND 128),
    redirect_uri TEXT NOT NULL CHECK (octet_length(redirect_uri) BETWEEN 1 AND 2048),
    code_challenge TEXT NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    state TEXT NOT NULL CHECK (octet_length(state) BETWEEN 1 AND 1024),
    resource TEXT NOT NULL CHECK (octet_length(resource) BETWEEN 1 AND 2048),
    device_id TEXT NOT NULL CHECK (octet_length(device_id) BETWEEN 1 AND 256),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','denied')),
    code_hash TEXT UNIQUE CHECK (code_hash ~ '^[0-9a-f]{64}$'),
    code_consumed_at TIMESTAMPTZ,
    grant_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()+interval '10 minutes',
    UNIQUE(company_id,id)
);
CREATE TABLE public.company_outside_agent_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    request_id UUID NOT NULL UNIQUE,
    bridge_identity TEXT NOT NULL,
    client_id TEXT NOT NULL,
    client_name TEXT NOT NULL,
    resource TEXT NOT NULL,
    device_id TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('read_only','manage_chats')),
    project_ids TEXT[] CHECK (cardinality(project_ids) BETWEEN 0 AND 100),
    membership_id UUID NOT NULL,
    membership_version BIGINT NOT NULL,
    device_authorization_id UUID NOT NULL REFERENCES public.company_device_authorizations(id),
    device_authorization_version BIGINT NOT NULL,
    human_identity_epoch BIGINT NOT NULL,
    human_device_epoch BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()+interval '30 days',
    revoked_at TIMESTAMPTZ,
    UNIQUE(company_id,id),
    FOREIGN KEY(company_id,request_id) REFERENCES public.company_outside_agent_requests(company_id,id),
    FOREIGN KEY(company_id,membership_id) REFERENCES public.company_human_memberships(company_id,id)
);
ALTER TABLE public.company_outside_agent_requests ADD CONSTRAINT outside_agent_request_grant_fk
    FOREIGN KEY(company_id,grant_id) REFERENCES public.company_outside_agent_grants(company_id,id);
CREATE TABLE public.company_outside_agent_credentials (
    token_hash TEXT PRIMARY KEY CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    company_id UUID NOT NULL,
    grant_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('access','refresh')),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    FOREIGN KEY(company_id,grant_id) REFERENCES public.company_outside_agent_grants(company_id,id)
);
CREATE TABLE public.company_outside_agent_actions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    grant_id UUID NOT NULL,
    tool TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('authorized','succeeded','failed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    settled_at TIMESTAMPTZ,
    FOREIGN KEY(company_id,grant_id) REFERENCES public.company_outside_agent_grants(company_id,id)
);
CREATE INDEX outside_agent_requests_company ON public.company_outside_agent_requests(company_id,created_at DESC);
CREATE INDEX outside_agent_grants_company ON public.company_outside_agent_grants(company_id,created_at DESC);
CREATE INDEX outside_agent_credentials_grant ON public.company_outside_agent_credentials(company_id,grant_id);

-- Runtime has no UPDATE privilege on human authority tables. Keep the locking
-- read inside this protected boundary instead of broadening runtime privileges.
CREATE FUNCTION public.company_outside_agent_human_authority(p_company UUID,p_token UUID)
RETURNS TABLE(membership_id UUID,membership_version BIGINT,authorization_id UUID,authorization_version BIGINT,human_identity_epoch BIGINT,human_device_epoch BIGINT)
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
    SELECT m.id,m.authorization_version,a.id,a.authorization_version,he.epoch,de.epoch
      FROM public.company_principal_tokens t
      JOIN public.company_human_memberships m ON m.company_id=t.company_id AND m.id=t.principal_id
      JOIN public.human_identities h ON h.id=m.human_identity_id
      JOIN public.company_device_authorizations a ON a.company_id=m.company_id
        AND a.membership_id=m.id AND a.id=t.device_authorization_id
      JOIN public.human_devices d ON d.id=a.device_id AND d.human_identity_id=m.human_identity_id
      JOIN public.company_outside_agent_root_epochs he ON he.root_kind='human' AND he.root_id=h.id
      JOIN public.company_outside_agent_root_epochs de ON de.root_kind='device' AND de.root_id=d.id
     WHERE t.company_id=p_company AND p_company=public.app_current_company_id() AND t.id=p_token
       AND t.principal_kind='human_membership' AND t.status='active' AND t.expires_at>clock_timestamp()
       AND t.authorization_version=m.authorization_version
       AND m.status='active' AND m.role IN ('owner','admin')
       AND h.status='active' AND d.status='active' AND a.status='active'
       AND (a.expires_at IS NULL OR a.expires_at>clock_timestamp())
     FOR SHARE OF m,h,a,d
$$;
REVOKE ALL ON FUNCTION public.company_outside_agent_human_authority(UUID,UUID) FROM PUBLIC;

CREATE FUNCTION public.company_outside_agent_grant_is_live(p_company UUID,p_grant UUID)
RETURNS BOOLEAN LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.company_outside_agent_grants g
        JOIN public.company_human_memberships m ON m.company_id=g.company_id AND m.id=g.membership_id
        JOIN public.human_identities h ON h.id=m.human_identity_id
        JOIN public.company_device_authorizations a ON a.company_id=g.company_id
            AND a.membership_id=m.id AND a.id=g.device_authorization_id
        JOIN public.human_devices d ON d.id=a.device_id AND d.human_identity_id=m.human_identity_id
        JOIN public.company_outside_agent_root_epochs he ON he.root_kind='human' AND he.root_id=h.id
        JOIN public.company_outside_agent_root_epochs de ON de.root_kind='device' AND de.root_id=d.id
        WHERE g.company_id=p_company AND g.id=p_grant AND p_company=public.app_current_company_id()
          AND g.revoked_at IS NULL AND g.expires_at>clock_timestamp()
          AND m.status='active' AND m.role IN ('owner','admin')
          AND m.authorization_version=g.membership_version
          AND h.status='active' AND d.status='active' AND a.status='active'
          AND a.authorization_version=g.device_authorization_version
          AND he.epoch=g.human_identity_epoch AND de.epoch=g.human_device_epoch
          AND (a.expires_at IS NULL OR a.expires_at>clock_timestamp())
    )
$$;
REVOKE ALL ON FUNCTION public.company_outside_agent_grant_is_live(UUID,UUID) FROM PUBLIC;

-- Permanent revocation prevents suspended/regranted identities reviving old tokens.
CREATE FUNCTION public.company_outside_agent_root_lapse()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_TABLE_NAME='company_human_memberships' THEN
        UPDATE public.company_outside_agent_grants SET revoked_at=clock_timestamp()
        WHERE revoked_at IS NULL AND company_id=NEW.company_id AND membership_id=NEW.id;
    ELSE
        UPDATE public.company_outside_agent_grants SET revoked_at=clock_timestamp()
        WHERE revoked_at IS NULL AND company_id=NEW.company_id AND device_authorization_id=NEW.id;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER outside_agent_membership_lapse AFTER UPDATE OF status,role,authorization_version ON public.company_human_memberships
    FOR EACH ROW WHEN (NEW.status<>'active' OR NEW.role NOT IN ('owner','admin') OR NEW.authorization_version<>OLD.authorization_version)
    EXECUTE FUNCTION public.company_outside_agent_root_lapse();
CREATE TRIGGER outside_agent_authorization_lapse AFTER UPDATE OF status,expires_at,authorization_version ON public.company_device_authorizations
    FOR EACH ROW WHEN (NEW.status<>'active' OR NEW.expires_at IS DISTINCT FROM OLD.expires_at OR NEW.authorization_version<>OLD.authorization_version)
    EXECUTE FUNCTION public.company_outside_agent_root_lapse();
REVOKE ALL ON FUNCTION public.company_outside_agent_root_lapse() FROM PUBLIC;

DO $$ DECLARE table_name TEXT; BEGIN
    FOREACH table_name IN ARRAY ARRAY['company_outside_agent_clients','company_outside_agent_requests','company_outside_agent_grants',
        'company_outside_agent_credentials','company_outside_agent_actions'] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',table_name);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',table_name);
        EXECUTE format('CREATE POLICY company_isolation ON public.%I USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id())',table_name);
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',table_name);
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
            EXECUTE format('GRANT SELECT,INSERT ON public.%I TO hsm_company_runtime',table_name);
        END IF;
    END LOOP;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT UPDATE(status,code_hash,code_consumed_at,grant_id) ON public.company_outside_agent_requests TO hsm_company_runtime;
        GRANT UPDATE(revoked_at) ON public.company_outside_agent_grants TO hsm_company_runtime;
        GRANT UPDATE(consumed_at) ON public.company_outside_agent_credentials TO hsm_company_runtime;
        GRANT UPDATE(outcome,settled_at) ON public.company_outside_agent_actions TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outside_agent_grant_is_live(UUID,UUID) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outside_agent_human_authority(UUID,UUID) TO hsm_company_runtime;
    END IF;
END $$;
