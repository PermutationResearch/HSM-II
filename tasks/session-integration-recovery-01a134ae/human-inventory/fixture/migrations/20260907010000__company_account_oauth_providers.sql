-- Upgrade reviewed platform entries only. Company overrides and existing
-- token accounts retain their authority and credentials.
UPDATE public.company_mcp_connectors
SET auth_mode = 'oauth2', native_runtime = 'openapi_http', updated_at = now()
WHERE company_id IS NULL AND builtin
  AND connector_key IN ('github', 'slack', 'notion', 'stripe')
  AND provider_key = connector_key AND auth_mode = 'bearer';
