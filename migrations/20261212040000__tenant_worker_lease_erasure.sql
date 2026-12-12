-- A direct lease deletion must still fail while audit history exists.
ALTER TABLE public.company_worker_environment_lease_events
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_worker_environment_lease_tool_grants
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;

-- Lease events already share the lease guard. Grants have a separate guard.
CREATE OR REPLACE FUNCTION public.company_worker_environment_lease_tool_grant_direct_dml_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF public.company_erasure_cascade_permits(OLD.company_id) THEN
            RETURN OLD;
        END IF;
    END IF;
    IF current_user NOT IN ('hsm_company_migration_owner', 'hsm_admin') THEN
        RAISE EXCEPTION 'worker environment tool grants are writable only through their guarded routine'
            USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END;
$$;
