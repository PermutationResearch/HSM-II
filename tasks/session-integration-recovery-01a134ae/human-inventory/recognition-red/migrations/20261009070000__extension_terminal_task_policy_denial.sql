-- Keep token task identity valid so the authoritative policy records terminal-task denial.
-- CREATE OR REPLACE preserves the existing function owner and ACL.
CREATE OR REPLACE FUNCTION public.company_extension_effect_authority_valid(
    p_company_id UUID,
    p_token_id UUID,
    p_extension_row_id UUID,
    p_principal_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_extension_id TEXT,
    p_extension_version TEXT,
    p_capability TEXT,
    p_effect TEXT,
    p_resource JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE stored_token RECORD; authority RECORD;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RETURN FALSE;
    END IF;
    -- Serialize against new kill switches while token/trust/rollout rows are
    -- locked below. This is the same mutable-authority fence used by telemetry.
    LOCK TABLE public.company_extension_kill_switches IN SHARE MODE;
    SELECT token.extension_row_id,token.principal_id,token.task_id,token.run_id,
           token.extension_id,token.extension_version,token.grants,
           token.expires_at,token.generation_epoch,token.revoked,
           token.rollout_id,token.rollout_state_version,
           token.provider_resolution_receipt_id
      INTO stored_token
      FROM public.company_extension_capability_tokens token
     WHERE token.token_id=p_token_id AND token.company_id=p_company_id
     FOR SHARE;
    IF NOT FOUND OR stored_token.revoked OR stored_token.expires_at<=clock_timestamp()
       OR stored_token.extension_row_id IS DISTINCT FROM p_extension_row_id
       OR stored_token.principal_id IS DISTINCT FROM p_principal_id
       OR stored_token.task_id IS DISTINCT FROM p_task_id
       OR stored_token.run_id IS DISTINCT FROM p_run_id
       OR stored_token.extension_id IS DISTINCT FROM p_extension_id
       OR stored_token.extension_version IS DISTINCT FROM p_extension_version
       OR NOT EXISTS (
           SELECT 1 FROM jsonb_array_elements(stored_token.grants) grant_row
            WHERE grant_row->>'capability'=p_capability
              AND grant_row->>'effect'=p_effect
              AND EXISTS (
                  SELECT 1 FROM jsonb_array_elements(grant_row->'resources') granted
                   WHERE granted=p_resource
                      OR (granted->>'scope'='tenant'
                          AND p_resource->>'scope'='exact'
                          AND granted->>'resourceType'=p_resource->>'resourceType')
              )
       ) THEN RETURN FALSE; END IF;

    SELECT extension.status,extension.generation_epoch,
           extension.granted_capabilities,extension.manifest
      INTO authority
      FROM public.company_extensions extension
     WHERE extension.id=p_extension_row_id AND extension.company_id=p_company_id
       AND extension.extension_id=p_extension_id
       AND extension.version=p_extension_version
     FOR SHARE;
    IF NOT FOUND OR authority.status<>'trusted'
       OR authority.generation_epoch IS DISTINCT FROM stored_token.generation_epoch
       OR NOT (authority.granted_capabilities ? p_capability)
       OR NOT EXISTS (
           SELECT 1 FROM jsonb_array_elements(
               COALESCE(authority.manifest#>'{spec,capabilities}','[]'::jsonb)
           ) manifest_capability
            WHERE manifest_capability->>'id'=p_capability
              AND manifest_capability->>'effect'=p_effect
       ) THEN RETURN FALSE; END IF;
    IF p_task_id IS NOT NULL THEN
        -- The token remains referentially bound after the task becomes terminal.
        -- The challenge, authorization, and operation guards independently bind
        -- and recheck the exact task state/digest; their policy projection makes
        -- terminal and unknown states an absorbing denial.
        PERFORM 1 FROM public.tasks task
         WHERE task.company_id=p_company_id AND task.id=p_task_id
         FOR SHARE;
        IF NOT FOUND THEN RETURN FALSE; END IF;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_extension_kill_switches kill
         WHERE kill.active AND (
            kill.scope='global'
            OR (kill.scope='company' AND kill.company_id=p_company_id)
            OR (kill.scope='extension' AND kill.company_id=p_company_id
                AND kill.extension_id=p_extension_id)
            OR (kill.scope='version' AND kill.company_id=p_company_id
                AND kill.extension_id=p_extension_id AND kill.version=p_extension_version)
            OR (kill.scope='run' AND kill.company_id=p_company_id AND kill.run_id=p_run_id)
         )
    ) THEN RETURN FALSE; END IF;
    IF stored_token.rollout_id IS NOT NULL THEN
        PERFORM 1
          FROM public.company_extension_tenant_rollouts rollout
          JOIN public.governance_events_stored receipt
            ON receipt.company_id=rollout.company_id
           AND receipt.id=stored_token.provider_resolution_receipt_id
         WHERE rollout.company_id=p_company_id
           AND rollout.rollout_id=stored_token.rollout_id
           AND rollout.extension_row_id=p_extension_row_id
           AND rollout.state_version=stored_token.rollout_state_version
           AND rollout.admitted_generation_epoch=stored_token.generation_epoch
           AND rollout.conformance_expires_at>clock_timestamp()
           AND rollout.status IN ('active','canary')
           AND (rollout.status<>'canary'
                OR (rollout.canary_started_at<=clock_timestamp()
                    AND rollout.canary_ends_at>clock_timestamp()))
           AND receipt.origin='system'
           AND receipt.action='extension_provider_resolution'
           AND receipt.subject_type='extension_capability'
           AND receipt.payload#>>'{resolution,selected,extensionId}'=p_extension_id
           AND receipt.payload#>>'{resolution,selected,extensionVersion}'=p_extension_version
           AND receipt.payload#>>'{request,capability}'=p_capability
           AND receipt.payload#>>'{request,effect}'=p_effect
           AND receipt.payload#>'{request,resource}'=p_resource
           AND EXISTS (
               SELECT 1 FROM jsonb_array_elements(
                   COALESCE(receipt.payload->'authoritativeProjections','[]'::jsonb)
               ) projection
                WHERE projection->>'rolloutId'=rollout.rollout_id::text
                  AND projection->>'rolloutStateVersion'=rollout.state_version::text
                  AND projection->>'extensionRowId'=p_extension_row_id::text
           )
         FOR SHARE OF rollout;
        IF NOT FOUND THEN RETURN FALSE; END IF;
    END IF;
    RETURN TRUE;
END;
$$;
