-- Final authority shape after all migrations: both main's and the desktop lane's cases present.
SELECT 'chk.desktop_assignments' AS probe,
       pg_get_constraintdef(oid) ~ 'human_desktop_agent''::text\)\s+AND \(COALESCE\(action_scope, ''''::text\) = ANY \(ARRAY\[''company_os:tasks''::text, ''company_os:assignments''::text\]\)' AS ok
  FROM pg_constraint WHERE conname='company_delegations_active_identity_chk'
UNION ALL
SELECT 'chk.crm_capture', pg_get_constraintdef(oid) LIKE '%human_crm_capture_agent%'
  FROM pg_constraint WHERE conname='company_delegations_active_identity_chk'
UNION ALL
SELECT 'chk.agent_app_grant', pg_get_constraintdef(oid) LIKE '%human_agent_app_grant%'
  FROM pg_constraint WHERE conname='company_delegations_active_identity_chk'
UNION ALL
SELECT 'fn.crm_capture', pg_get_functiondef('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'::regprocedure) LIKE '%crm-email-capture%'
UNION ALL
SELECT 'fn.desktop_assignments', pg_get_functiondef('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'::regprocedure) LIKE '%company_os:assignments%'
UNION ALL
SELECT 'fn.assignment_root_exists', to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)') IS NOT NULL
UNION ALL
SELECT 'fn.runtime_can_execute', has_function_privilege('hsm_company_runtime','public.company_human_desktop_delegation_root_is_live(uuid,uuid)','EXECUTE')
UNION ALL
SELECT 'tbl.surface_input_state', to_regclass('public.company_surface_input_state') IS NOT NULL
UNION ALL
SELECT 'tbl.refresh_attempts', to_regclass('public.company_operational_refresh_attempts') IS NOT NULL
UNION ALL
SELECT 'tbl.erasure_outbox', to_regclass('public.company_erasure_outbox') IS NOT NULL;
