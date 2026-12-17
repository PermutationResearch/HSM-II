-- The authenticated operator MCP projection runs on the read-only pool.
-- Grant only the columns selected or ordered by that projection; the table
-- also contains transport and credential configuration it does not need.
DO $$
BEGIN
    IF to_regrole('hsm_company_readonly') IS NOT NULL THEN
        GRANT SELECT (
            id, company_id, connector_key, label, provider_key, auth_mode, status,
            policy, metadata, last_success_at, last_failure_at, last_error, updated_at
        ) ON public.company_connectors TO hsm_company_readonly;
    END IF;
END $$;
