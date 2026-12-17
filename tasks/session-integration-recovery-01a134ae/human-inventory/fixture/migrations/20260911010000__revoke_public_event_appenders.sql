-- Event append helpers run as the migration owner because projection triggers
-- must write owner-protected ledgers. They are trigger internals, not an
-- application API: PostgreSQL grants EXECUTE to PUBLIC on new functions unless
-- it is explicitly revoked.

REVOKE ALL PRIVILEGES ON FUNCTION
    public.company_run_fork_append_transition(UUID, UUID, JSONB, JSONB),
    public.company_run_fork_branch_append_transition(UUID, UUID, JSONB, JSONB),
    public.company_active_model_append_transition(UUID, JSONB, JSONB)
FROM PUBLIC;

-- Remove any direct grants as well, so this repair stays correct if a lane was
-- provisioned differently before PUBLIC was revoked. Trigger execution does
-- not require the row-changing caller to hold EXECUTE on the trigger's helper.
REVOKE ALL PRIVILEGES ON FUNCTION
    public.company_run_fork_append_transition(UUID, UUID, JSONB, JSONB),
    public.company_run_fork_branch_append_transition(UUID, UUID, JSONB, JSONB),
    public.company_active_model_append_transition(UUID, JSONB, JSONB)
FROM hsm_company_runtime, hsm_company_executor,
     hsm_company_reconciler, hsm_company_readonly;

DO $$
DECLARE
    role_name TEXT;
    function_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_company_runtime',
        'hsm_company_executor',
        'hsm_company_reconciler',
        'hsm_company_readonly'
    ] LOOP
        FOREACH function_name IN ARRAY ARRAY[
            'public.company_run_fork_append_transition(uuid,uuid,jsonb,jsonb)',
            'public.company_run_fork_branch_append_transition(uuid,uuid,jsonb,jsonb)',
            'public.company_active_model_append_transition(uuid,jsonb,jsonb)'
        ] LOOP
            IF has_function_privilege(role_name, function_name, 'EXECUTE') THEN
                RAISE EXCEPTION
                    'application role % still has EXECUTE on owner event appender %',
                    role_name,
                    function_name
                    USING ERRCODE = '42501';
            END IF;
        END LOOP;
    END LOOP;
END
$$;

COMMENT ON FUNCTION public.company_run_fork_append_transition(UUID, UUID, JSONB, JSONB) IS
    'Trigger-internal owner writer; direct application-lane execution is forbidden.';
COMMENT ON FUNCTION public.company_run_fork_branch_append_transition(UUID, UUID, JSONB, JSONB) IS
    'Trigger-internal owner writer; direct application-lane execution is forbidden.';
COMMENT ON FUNCTION public.company_active_model_append_transition(UUID, JSONB, JSONB) IS
    'Trigger-internal owner writer; direct application-lane execution is forbidden.';
