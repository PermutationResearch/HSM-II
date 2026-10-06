-- An owner membership supplies oversight only while a human can authenticate
-- through an active identity, device, and company authorization. Keep the
-- adapter-less owner agent as the explicit bootstrap/recovery exception: older
-- installations use that row to create the first human device authorization.
-- Both agent suspension and privileged-role succession call this one predicate.
CREATE OR REPLACE FUNCTION public.company_has_active_human_owner(p_company_id uuid)
 RETURNS boolean
 LANGUAGE sql
 VOLATILE
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
    SELECT EXISTS (
               SELECT 1 FROM public.company_agents a
                WHERE a.company_id = p_company_id
                  AND a.status = 'active'
                  AND lower(a.role) = 'owner'
                  AND a.adapter_type IS NULL)
        OR EXISTS (
               SELECT 1
                 FROM public.company_human_memberships m
                 JOIN public.human_identities h
                   ON h.id = m.human_identity_id AND h.status = 'active'
                 JOIN public.company_device_authorizations da
                   ON da.company_id = m.company_id
                  AND da.membership_id = m.id
                  AND da.status = 'active'
                  AND (da.expires_at IS NULL OR da.expires_at > clock_timestamp())
                 JOIN public.human_devices d
                   ON d.id = da.device_id
                  AND d.human_identity_id = h.id
                  AND d.status = 'active'
                WHERE m.company_id = p_company_id
                  AND m.status = 'active'
                  AND m.role = 'owner')
$function$;
