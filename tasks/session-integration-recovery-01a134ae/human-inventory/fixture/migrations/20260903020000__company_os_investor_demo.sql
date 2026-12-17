-- Isolated, synthetic Company OS investor sandboxes.
--
-- Investor access is intentionally a separate capability from a normal
-- company principal. The invite and session token hashes are persisted here,
-- while the plaintext values exist only at issuance/redeem time. The runtime
-- role reaches these tables through narrow SECURITY DEFINER functions so a
-- pre-tenant invite lookup never needs to disable tenant isolation.

CREATE TABLE IF NOT EXISTS public.company_os_demo_trials (
    id                  UUID PRIMARY KEY,
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    invite_code_hash    TEXT NOT NULL UNIQUE,
    status              TEXT NOT NULL DEFAULT 'active',
    expires_at          TIMESTAMPTZ NOT NULL,
    redeemed_at         TIMESTAMPTZ,
    investor_label      TEXT,
    seeded_pack_id      TEXT NOT NULL,
    seeded_pack_version TEXT NOT NULL,
    max_actions         INTEGER NOT NULL DEFAULT 12,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    revoked_at          TIMESTAMPTZ,

    CONSTRAINT company_os_demo_trial_status_check
        CHECK (status IN ('active', 'expired', 'revoked')),
    CONSTRAINT company_os_demo_trial_invite_hash_check
        CHECK (invite_code_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_os_demo_trial_label_check
        CHECK (investor_label IS NULL OR (length(btrim(investor_label)) > 0 AND octet_length(investor_label) <= 160)),
    CONSTRAINT company_os_demo_trial_pack_id_check
        CHECK (seeded_pack_id ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}$'),
    CONSTRAINT company_os_demo_trial_pack_version_check
        CHECK (seeded_pack_version ~ '^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?$'),
    CONSTRAINT company_os_demo_trial_max_actions_check
        CHECK (max_actions BETWEEN 1 AND 100),
    UNIQUE (id, company_id)
);

CREATE INDEX IF NOT EXISTS company_os_demo_trials_expiry_idx
    ON public.company_os_demo_trials(status, expires_at);

CREATE INDEX IF NOT EXISTS company_os_demo_trials_company_idx
    ON public.company_os_demo_trials(company_id);

CREATE TABLE IF NOT EXISTS public.company_os_demo_sessions (
    id              UUID PRIMARY KEY,
    trial_id        UUID NOT NULL REFERENCES public.company_os_demo_trials(id) ON DELETE CASCADE,
    company_id      UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    token_hash      TEXT NOT NULL UNIQUE,
    status          TEXT NOT NULL DEFAULT 'active',
    expires_at      TIMESTAMPTZ NOT NULL,
    last_seen_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    action_count    INTEGER NOT NULL DEFAULT 0,
    max_actions     INTEGER NOT NULL DEFAULT 12,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_os_demo_session_status_check
        CHECK (status IN ('active', 'expired', 'revoked')),
    CONSTRAINT company_os_demo_session_token_hash_check
        CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_os_demo_session_action_count_check
        CHECK (action_count >= 0),
    CONSTRAINT company_os_demo_session_max_actions_check
        CHECK (max_actions BETWEEN 1 AND 100),
    CONSTRAINT company_os_demo_session_trial_company_fk
        FOREIGN KEY (trial_id, company_id)
        REFERENCES public.company_os_demo_trials(id, company_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS company_os_demo_sessions_trial_idx
    ON public.company_os_demo_sessions(trial_id, status);

CREATE INDEX IF NOT EXISTS company_os_demo_sessions_expiry_idx
    ON public.company_os_demo_sessions(status, expires_at);

CREATE TABLE IF NOT EXISTS public.company_os_demo_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    trial_id        UUID REFERENCES public.company_os_demo_trials(id) ON DELETE CASCADE,
    session_id      UUID REFERENCES public.company_os_demo_sessions(id) ON DELETE CASCADE,
    company_id      UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    event_type      TEXT NOT NULL,
    metadata        JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT company_os_demo_event_type_check
        CHECK (event_type ~ '^[a-z][a-z0-9_]{1,63}$'),
    CONSTRAINT company_os_demo_event_metadata_check
        CHECK (jsonb_typeof(metadata) = 'object' AND octet_length(metadata::text) <= 8192)
);

CREATE INDEX IF NOT EXISTS company_os_demo_events_trial_idx
    ON public.company_os_demo_events(trial_id, created_at DESC);

CREATE INDEX IF NOT EXISTS company_os_demo_events_company_idx
    ON public.company_os_demo_events(company_id, created_at DESC);

CREATE OR REPLACE FUNCTION public.company_os_demo_events_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Tenant deletion cascades through this evidence table. Direct rewrites
    -- remain forbidden so the demo audit trail is still append-only.
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_os_demo_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_os_demo_events_immutable_guard() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_os_demo_events_immutable_trg
    ON public.company_os_demo_events;
CREATE TRIGGER company_os_demo_events_immutable_trg
    BEFORE UPDATE OR DELETE ON public.company_os_demo_events
    FOR EACH ROW EXECUTE FUNCTION public.company_os_demo_events_immutable_guard();

-- These tables are tenant-owned, but the token exchange happens before a
-- tenant can be known. The functions below are the only runtime write/read
-- surface and return a deliberately small projection.
ALTER TABLE public.company_os_demo_trials ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_demo_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_demo_events ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS company_isolation ON public.company_os_demo_trials;
CREATE POLICY company_isolation ON public.company_os_demo_trials
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

DROP POLICY IF EXISTS company_isolation ON public.company_os_demo_sessions;
CREATE POLICY company_isolation ON public.company_os_demo_sessions
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

DROP POLICY IF EXISTS company_isolation ON public.company_os_demo_events;
CREATE POLICY company_isolation ON public.company_os_demo_events
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_os_demo_trials,
              public.company_os_demo_sessions,
              public.company_os_demo_events
    FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_os_demo_issue_trial(
    p_trial_id UUID,
    p_company_id UUID,
    p_invite_code_hash TEXT,
    p_expires_at TIMESTAMPTZ,
    p_investor_label TEXT,
    p_seeded_pack_id TEXT,
    p_seeded_pack_version TEXT,
    p_max_actions INTEGER
) RETURNS TABLE(
    trial_id UUID,
    company_id UUID,
    expires_at TIMESTAMPTZ
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_invite_code_hash IS NULL OR p_invite_code_hash !~ '^[0-9a-f]{64}$'
       OR p_expires_at <= clock_timestamp()
       OR p_max_actions NOT BETWEEN 1 AND 100 THEN
        RAISE EXCEPTION 'invalid Company OS demo trial parameters'
            USING ERRCODE = '22023';
    END IF;

    INSERT INTO public.company_os_demo_trials(
        id, company_id, invite_code_hash, expires_at, investor_label,
        seeded_pack_id, seeded_pack_version, max_actions
    )
    VALUES (
        p_trial_id, p_company_id, p_invite_code_hash, p_expires_at,
        NULLIF(btrim(p_investor_label), ''), p_seeded_pack_id,
        p_seeded_pack_version, p_max_actions
    );

    INSERT INTO public.company_os_demo_events(
        trial_id, company_id, event_type, metadata
    )
    VALUES (
        p_trial_id, p_company_id, 'provisioned',
        jsonb_build_object(
            'sandbox', true,
            'pack_id', p_seeded_pack_id,
            'pack_version', p_seeded_pack_version,
            'max_actions', p_max_actions
        )
    );

    RETURN QUERY SELECT p_trial_id, p_company_id, p_expires_at;
END
$$;

CREATE OR REPLACE FUNCTION public.company_os_demo_redeem(
    p_invite_code_hash TEXT,
    p_session_token_hash TEXT,
    p_session_expires_at TIMESTAMPTZ,
    p_now TIMESTAMPTZ
) RETURNS TABLE(
    session_id UUID,
    trial_id UUID,
    company_id UUID,
    company_slug TEXT,
    company_display_name TEXT,
    investor_label TEXT,
    pack_id TEXT,
    pack_version TEXT,
    expires_at TIMESTAMPTZ
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    trial public.company_os_demo_trials%ROWTYPE;
    effective_expiry TIMESTAMPTZ;
    new_session_id UUID := gen_random_uuid();
BEGIN
    IF p_invite_code_hash IS NULL OR p_invite_code_hash !~ '^[0-9a-f]{64}$'
       OR p_session_token_hash IS NULL OR p_session_token_hash !~ '^[0-9a-f]{64}$'
       OR p_session_expires_at IS NULL OR p_now IS NULL THEN
        RETURN;
    END IF;

    SELECT * INTO trial
      FROM public.company_os_demo_trials
     WHERE invite_code_hash = p_invite_code_hash
     FOR UPDATE;

    IF NOT FOUND OR trial.status <> 'active' OR trial.redeemed_at IS NOT NULL THEN
        RETURN;
    END IF;

    IF trial.expires_at <= p_now THEN
        UPDATE public.company_os_demo_trials
           SET status = 'expired'
         WHERE id = trial.id;
        INSERT INTO public.company_os_demo_events(trial_id, company_id, event_type, metadata)
        VALUES (trial.id, trial.company_id, 'expired', jsonb_build_object('source', 'redeem'));
        RETURN;
    END IF;

    effective_expiry := LEAST(trial.expires_at, p_session_expires_at);
    IF effective_expiry <= p_now THEN
        RETURN;
    END IF;

    INSERT INTO public.company_os_demo_sessions(
        id, trial_id, company_id, token_hash, expires_at, max_actions
    )
    VALUES (
        new_session_id, trial.id, trial.company_id, p_session_token_hash,
        effective_expiry, trial.max_actions
    );

    UPDATE public.company_os_demo_trials
       SET redeemed_at = p_now
     WHERE id = trial.id;

    INSERT INTO public.company_os_demo_events(
        trial_id, session_id, company_id, event_type, metadata
    )
    VALUES (
        trial.id, new_session_id, trial.company_id, 'redeemed',
        jsonb_build_object('session_expires_at', effective_expiry)
    );

    RETURN QUERY
    SELECT new_session_id, trial.id, trial.company_id,
           company.slug, company.display_name, trial.investor_label,
           trial.seeded_pack_id, trial.seeded_pack_version, effective_expiry
      FROM public.companies company
     WHERE company.id = trial.company_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_os_demo_session_projection(
    p_token_hash TEXT,
    p_now TIMESTAMPTZ
) RETURNS TABLE(
    session_id UUID,
    trial_id UUID,
    company_id UUID,
    company_slug TEXT,
    company_display_name TEXT,
    investor_label TEXT,
    pack_id TEXT,
    pack_version TEXT,
    expires_at TIMESTAMPTZ,
    action_count INTEGER,
    max_actions INTEGER
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    session_row public.company_os_demo_sessions%ROWTYPE;
BEGIN
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' OR p_now IS NULL THEN
        RETURN;
    END IF;

    SELECT * INTO session_row
      FROM public.company_os_demo_sessions
     WHERE token_hash = p_token_hash
     FOR UPDATE;

    IF NOT FOUND OR session_row.status <> 'active' THEN
        RETURN;
    END IF;

    IF session_row.expires_at <= p_now THEN
        UPDATE public.company_os_demo_sessions
           SET status = 'expired'
         WHERE id = session_row.id;
        INSERT INTO public.company_os_demo_events(
            trial_id, session_id, company_id, event_type, metadata
        )
        VALUES (
            session_row.trial_id, session_row.id, session_row.company_id,
            'session_expired', '{}'::jsonb
        );
        RETURN;
    END IF;

    UPDATE public.company_os_demo_sessions
       SET last_seen_at = p_now
     WHERE id = session_row.id;

    RETURN QUERY
    SELECT session_row.id, trial.id, session_row.company_id,
           company.slug, company.display_name, trial.investor_label,
           trial.seeded_pack_id, trial.seeded_pack_version,
           session_row.expires_at, session_row.action_count, session_row.max_actions
      FROM public.company_os_demo_trials trial
      JOIN public.companies company ON company.id = session_row.company_id
     WHERE trial.id = session_row.trial_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_os_demo_record_action(
    p_token_hash TEXT,
    p_action TEXT,
    p_now TIMESTAMPTZ
) RETURNS TABLE(
    session_id UUID,
    trial_id UUID,
    company_id UUID,
    company_slug TEXT,
    company_display_name TEXT,
    investor_label TEXT,
    pack_id TEXT,
    pack_version TEXT,
    expires_at TIMESTAMPTZ,
    action_count INTEGER,
    max_actions INTEGER
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    session_row public.company_os_demo_sessions%ROWTYPE;
    trial_row public.company_os_demo_trials%ROWTYPE;
    new_action_count INTEGER;
BEGIN
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$'
       OR p_now IS NULL
       OR p_action NOT IN (
           'prepare_document',
           'prepare_invoice',
           'route_maintenance_request',
           'summarize_meeting'
       ) THEN
        RETURN;
    END IF;

    SELECT * INTO session_row
      FROM public.company_os_demo_sessions
     WHERE token_hash = p_token_hash
     FOR UPDATE;

    IF NOT FOUND OR session_row.status <> 'active' OR session_row.expires_at <= p_now
       OR session_row.action_count >= session_row.max_actions THEN
        RETURN;
    END IF;

    SELECT * INTO trial_row
      FROM public.company_os_demo_trials
     WHERE id = session_row.trial_id
     FOR SHARE;
    IF NOT FOUND OR trial_row.status <> 'active' OR trial_row.expires_at <= p_now THEN
        RETURN;
    END IF;

    new_action_count := session_row.action_count + 1;
    UPDATE public.company_os_demo_sessions
       SET action_count = new_action_count, last_seen_at = p_now
     WHERE id = session_row.id;

    INSERT INTO public.company_os_demo_events(
        trial_id, session_id, company_id, event_type, metadata
    )
    VALUES (
        session_row.trial_id, session_row.id, session_row.company_id,
        'action_run', jsonb_build_object(
            'workflow_id', p_action,
            'action_number', new_action_count,
            'sandbox', true
        )
    );

    RETURN QUERY
    SELECT session_row.id, trial_row.id, session_row.company_id,
           company.slug, company.display_name, trial_row.investor_label,
           trial_row.seeded_pack_id, trial_row.seeded_pack_version,
           session_row.expires_at, new_action_count, session_row.max_actions
      FROM public.companies company
     WHERE company.id = session_row.company_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_os_demo_revoke_trial(
    p_trial_id UUID,
    p_now TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    target_company_id UUID;
    changed BOOLEAN := FALSE;
BEGIN
    SELECT company_id INTO target_company_id
      FROM public.company_os_demo_trials
     WHERE id = p_trial_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RETURN FALSE;
    END IF;

    UPDATE public.company_os_demo_trials
       SET status = 'revoked', revoked_at = COALESCE(p_now, clock_timestamp())
     WHERE id = p_trial_id AND status <> 'revoked';
    changed := FOUND;

    UPDATE public.company_os_demo_sessions
       SET status = 'revoked'
     WHERE trial_id = p_trial_id AND status = 'active';

    IF changed THEN
        INSERT INTO public.company_os_demo_events(
            trial_id, company_id, event_type, metadata
        )
        VALUES (p_trial_id, target_company_id, 'revoked', '{}'::jsonb);
    END IF;
    RETURN TRUE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_os_demo_trial_status(
    p_trial_id UUID
) RETURNS TABLE(
    trial_id UUID,
    company_display_name TEXT,
    investor_label TEXT,
    status TEXT,
    expires_at TIMESTAMPTZ,
    redeemed_at TIMESTAMPTZ,
    action_count BIGINT,
    max_actions INTEGER
)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT trial.id, company.display_name, trial.investor_label, trial.status,
           trial.expires_at, trial.redeemed_at,
           COALESCE(SUM(session.action_count), 0)::bigint, trial.max_actions
      FROM public.company_os_demo_trials trial
      JOIN public.companies company ON company.id = trial.company_id
      LEFT JOIN public.company_os_demo_sessions session ON session.trial_id = trial.id
     WHERE trial.id = p_trial_id
     GROUP BY trial.id, company.display_name, trial.investor_label,
              trial.status, trial.expires_at, trial.redeemed_at, trial.max_actions
$$;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_os_demo_issue_trial(UUID,UUID,TEXT,TIMESTAMPTZ,TEXT,TEXT,TEXT,INTEGER) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_redeem(TEXT,TEXT,TIMESTAMPTZ,TIMESTAMPTZ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_session_projection(TEXT,TIMESTAMPTZ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_record_action(TEXT,TEXT,TIMESTAMPTZ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_revoke_trial(UUID,TIMESTAMPTZ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_trial_status(UUID) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION public.company_os_demo_issue_trial(UUID,UUID,TEXT,TIMESTAMPTZ,TEXT,TEXT,TEXT,INTEGER) TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_redeem(TEXT,TEXT,TIMESTAMPTZ,TIMESTAMPTZ) TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_session_projection(TEXT,TIMESTAMPTZ) TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_record_action(TEXT,TEXT,TIMESTAMPTZ) TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_revoke_trial(UUID,TIMESTAMPTZ) TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_os_demo_trial_status(UUID) TO hsm_admin;
    END IF;
END
$do$;

REVOKE ALL ON FUNCTION public.company_os_demo_issue_trial(UUID,UUID,TEXT,TIMESTAMPTZ,TEXT,TEXT,TEXT,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_os_demo_redeem(TEXT,TEXT,TIMESTAMPTZ,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_os_demo_session_projection(TEXT,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_os_demo_record_action(TEXT,TEXT,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_os_demo_revoke_trial(UUID,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_os_demo_trial_status(UUID) FROM PUBLIC;

COMMENT ON TABLE public.company_os_demo_trials IS
    'One-time, expiring synthetic Company OS investor sandbox invitations; no production company access.';
COMMENT ON TABLE public.company_os_demo_sessions IS
    'Opaque short-lived investor demo sessions; plaintext session tokens are never stored.';
COMMENT ON TABLE public.company_os_demo_events IS
    'Append-only safe audit trail for investor sandbox provisioning, redemption, revocation, and bounded fixture actions.';
