-- Catalog reads bind the compiled plan to the verified token revision.
-- Preserve the existing column-level boundary around bearer hashes.
GRANT SELECT (authorization_version) ON public.company_principal_tokens TO hsm_company_runtime;
