-- The companies PATCH projection always includes these nullable definitions.
-- They were added after the metadata-protecting column grants, so grant only
-- the missing columns and retain the protected metadata writer boundary.
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT UPDATE (attractor_definition, minimum_viable_operating_set)
            ON public.companies TO hsm_company_runtime;
    END IF;
END $do$;
