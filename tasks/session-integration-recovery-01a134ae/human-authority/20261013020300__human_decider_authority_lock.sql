-- Keep the human approval caller's locking authority read inside its
-- transaction without exposing credential columns or granting direct writes.
-- The expiry selector distinguishes fresh human decisions from already-issued
-- standing grants; all durable authority and explicit revocation checks remain.
CREATE FUNCTION public.company_human_decider_authority_lock(
    p_company_id UUID,
    p_token_id UUID,
    p_actor TEXT,
    p_require_unexpired_token BOOLEAN
) RETURNS TABLE(membership_id UUID, human_identity_id UUID, role TEXT)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN QUERY
    SELECT membership.id, identity.id, membership.role
      FROM public.company_principal_tokens token
      JOIN public.company_human_memberships membership
        ON membership.company_id=token.company_id
       AND membership.id=token.principal_id
      JOIN public.human_identities identity
        ON identity.id=membership.human_identity_id
      JOIN public.company_device_authorizations device_authorization
        ON device_authorization.company_id=token.company_id
       AND device_authorization.id=token.device_authorization_id
       AND device_authorization.membership_id=membership.id
      JOIN public.human_devices device
        ON device.id=device_authorization.device_id
       AND device.human_identity_id=membership.human_identity_id
     WHERE token.company_id=p_company_id AND token.id=p_token_id
       AND token.principal=p_actor AND token.principal_kind='human_membership'
       AND token.status='active' AND token.revoked_at IS NULL
       AND (NOT p_require_unexpired_token OR token.expires_at IS NULL
            OR token.expires_at>clock_timestamp())
       AND token.authorization_version=membership.authorization_version
       AND membership.status='active' AND identity.status='active'
       AND device_authorization.status='active'
       AND (device_authorization.expires_at IS NULL
            OR device_authorization.expires_at>clock_timestamp())
       AND device.status='active'
     LIMIT 1
     FOR SHARE OF token,membership,identity,device_authorization,device;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN)
    TO hsm_company_runtime;

COMMENT ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) IS
    'Tenant-bound human decision authority read; five transaction-held shared locks, no writes or credential hashes.';
