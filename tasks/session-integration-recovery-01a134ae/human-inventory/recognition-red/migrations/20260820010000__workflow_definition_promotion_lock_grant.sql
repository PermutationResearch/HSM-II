-- Promotion serialization locks the immutable definition-version row with
-- SELECT ... FOR UPDATE. PostgreSQL therefore requires UPDATE privilege even
-- though the immutable trigger refuses every actual UPDATE or DELETE.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT UPDATE ON public.company_workflow_definition_versions
            TO hsm_company_runtime;
        REVOKE DELETE ON public.company_workflow_definition_versions
            FROM hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON TABLE public.company_workflow_definition_versions IS
    'Immutable authored workflow versions. Runtime UPDATE privilege exists only so promotion inserts can take a row lock; the immutable trigger rejects actual updates and deletes.';
