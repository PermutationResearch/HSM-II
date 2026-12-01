-- Stop routine token authentication from flooding the authority ledger.
--
-- `last_used_at` is part of the principal-token authority snapshot, so every
-- stamping authentication appended a full-row `principal_token_changed.v1`
-- event and serialized concurrent requests on the token row. On the operating
-- database that was 1.88M events (99.8% of company_authority_events), all of
-- them unkeyed and differing from their predecessor only in `last_used_at`.
--
-- The stamp now runs only when it records something a reader needs:
--   * the stamp's authority event would carry an Idempotency-Key (read through
--     company_authority_trusted_setting, exactly as the event trigger reads
--     it). That event is what makes a replayed key collide on
--     company_authority_events_idempotency_uq during authentication, so such
--     requests keep stamping every time;
--   * the registry name changed, so `principal` must be refreshed;
--   * the recorded use is missing or older than 60 seconds.
-- Otherwise the token row is pinned with FOR SHARE instead of updated. That
-- keeps the old ordering against revocation (a concurrent revoke waits for the
-- request and the share lock re-checks the row it waited on) without making
-- concurrent readers of one token wait for each other. The decision read takes
-- no lock, so a transaction never upgrades a share lock it already holds.
--
-- The read-only branch (p_stamp_usage = FALSE) is unchanged.
CREATE OR REPLACE FUNCTION public.company_authenticate_principal_token(
    p_company_id UUID,
    p_token_hash TEXT,
    p_stamp_usage BOOLEAN
) RETURNS TABLE(token_id UUID, principal TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    bound_company_id UUID;
    matched BIGINT;
    candidate_id UUID;
    candidate_name TEXT;
    recorded_principal TEXT;
    recorded_use TIMESTAMPTZ;
    recorded_authorization_version BIGINT;
BEGIN
    bound_company_id := public.app_current_company_id();
    IF bound_company_id IS NOT NULL AND bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501', MESSAGE='tenant context mismatch';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION USING ERRCODE='22023', MESSAGE='invalid principal token hash';
    END IF;
    IF p_stamp_usage AND bound_company_id IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
    IF p_stamp_usage THEN
        WITH identity AS (
            SELECT a.id,'company_agent'::text kind,a.name current_name
              FROM public.company_agents a WHERE a.company_id=p_company_id AND a.status='active'
            UNION ALL
            SELECT b.id,'agent_binding'::text,b.label
              FROM public.agent_bindings b WHERE b.company_id=p_company_id AND b.status='active'
            UNION ALL
            SELECT m.id,'human_membership'::text,'human-membership:'||m.id::text
             FROM public.company_human_memberships m
              JOIN public.human_identities h ON h.id=m.human_identity_id AND h.status='active'
             WHERE m.company_id=p_company_id AND m.status='active'
        )
        SELECT t.id,identity.current_name,t.principal,t.last_used_at,t.authorization_version
          INTO candidate_id,candidate_name,recorded_principal,recorded_use,recorded_authorization_version
          FROM public.company_principal_tokens t
          JOIN identity ON t.principal_id=identity.id AND t.principal_kind=identity.kind
          LEFT JOIN public.company_human_memberships membership
            ON membership.id=t.principal_id AND t.principal_kind='human_membership'
          LEFT JOIN public.company_device_authorizations da
            ON da.id=t.device_authorization_id AND da.company_id=t.company_id
           AND da.membership_id=t.principal_id AND da.status='active'
           AND (da.expires_at IS NULL OR da.expires_at>clock_timestamp())
         WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash
           AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=t.id)
           AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
           AND (t.principal_kind<>'human_membership' OR (
                da.id IS NOT NULL AND t.authorization_version=membership.authorization_version
           ));
        IF candidate_id IS NULL THEN
            RETURN;
        END IF;

        -- Same trusted read the authority event trigger uses, so the stamp is
        -- kept exactly when its event would carry the retry key.
        IF NULLIF(btrim(public.company_authority_trusted_setting('hsm.event_idempotency_key')), '') IS NOT NULL
           OR recorded_principal IS DISTINCT FROM candidate_name
           OR recorded_use IS NULL
           OR recorded_use <= clock_timestamp() - interval '60 seconds' THEN
            RETURN QUERY
            WITH identity AS (
                SELECT a.id,'company_agent'::text kind,a.name current_name
                  FROM public.company_agents a WHERE a.company_id=p_company_id AND a.status='active'
                UNION ALL
                SELECT b.id,'agent_binding'::text,b.label
                  FROM public.agent_bindings b WHERE b.company_id=p_company_id AND b.status='active'
                UNION ALL
                SELECT m.id,'human_membership'::text,'human-membership:'||m.id::text
                 FROM public.company_human_memberships m
                  JOIN public.human_identities h ON h.id=m.human_identity_id AND h.status='active'
                 WHERE m.company_id=p_company_id AND m.status='active'
            ), eligible AS (
                SELECT t.id,identity.current_name
                  FROM public.company_principal_tokens t
                  JOIN identity ON t.principal_id=identity.id AND t.principal_kind=identity.kind
                  LEFT JOIN public.company_human_memberships membership
                    ON membership.id=t.principal_id AND t.principal_kind='human_membership'
                  LEFT JOIN public.company_device_authorizations da
                    ON da.id=t.device_authorization_id AND da.company_id=t.company_id
                   AND da.membership_id=t.principal_id AND da.status='active'
                   AND (da.expires_at IS NULL OR da.expires_at>clock_timestamp())
                 WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash
                   AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=t.id)
                   AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
                   AND (t.principal_kind<>'human_membership' OR (
                        da.id IS NOT NULL AND t.authorization_version=membership.authorization_version
                   ))
            )
            UPDATE public.company_principal_tokens t
               SET last_used_at=clock_timestamp(),principal=eligible.current_name
              FROM eligible
             WHERE t.id=eligible.id
            RETURNING t.id,t.principal;
        ELSE
            RETURN QUERY
            SELECT t.id,t.principal
              FROM public.company_principal_tokens t
             WHERE t.id=candidate_id AND t.company_id=p_company_id AND t.token_hash=p_token_hash
               AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
               AND t.principal=candidate_name
               AND t.authorization_version IS NOT DISTINCT FROM recorded_authorization_version
               FOR SHARE;
        END IF;
    ELSE
        RETURN QUERY
        SELECT t.id,t.principal
          FROM public.company_principal_tokens t
          LEFT JOIN public.company_agents a ON a.company_id=t.company_id AND a.id=t.principal_id
             AND a.status='active' AND t.principal_kind='company_agent'
          LEFT JOIN public.agent_bindings b ON b.company_id=t.company_id AND b.id=t.principal_id
             AND b.status='active' AND t.principal_kind='agent_binding'
          LEFT JOIN public.company_human_memberships m ON m.company_id=t.company_id AND m.id=t.principal_id
             AND m.status='active' AND t.principal_kind='human_membership'
          LEFT JOIN public.human_identities h ON h.id=m.human_identity_id AND h.status='active'
          LEFT JOIN public.company_device_authorizations da ON da.id=t.device_authorization_id
             AND da.company_id=t.company_id AND da.membership_id=m.id AND da.status='active'
             AND (da.expires_at IS NULL OR da.expires_at>clock_timestamp())
         WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=t.id)
               AND t.status='active'
           AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
           AND ((t.principal_kind='company_agent' AND a.id IS NOT NULL)
             OR (t.principal_kind='agent_binding' AND b.id IS NOT NULL)
             OR (t.principal_kind='human_membership' AND h.id IS NOT NULL AND da.id IS NOT NULL
                 AND t.authorization_version=m.authorization_version));
        GET DIAGNOSTICS matched=ROW_COUNT;
    END IF;
    IF matched=1 AND bound_company_id IS NULL AND NOT p_stamp_usage THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
END
$$;
