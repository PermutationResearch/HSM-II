-- Company deletion must be able to erase executable plans and workbench helper
-- versions (audit F#11).
--
-- 20260921010000 and 20261004060000 made company_executable_plans and
-- company_workbench_helper_versions append-only with BEFORE DELETE triggers
-- that refused every DELETE, while both tables' company_id FKs are
-- ON DELETE CASCADE. Deleting a company that had registered a plan or a
-- helper therefore failed with SQLSTATE 55000 and could never complete.
-- Both ledgers stay append-only for direct writes; only a cascade from the
-- company's own deletion may remove their rows. PostgreSQL can run the
-- child-row cascade before the parent row is invisible, so trigger depth
-- identifies the FK-driven delete (same pattern as 20260730090000).
--
-- Ported from fix/audit-tenant-security (20261006020100), renumbered after
-- main's migration head. No later migration on main redefines either function.

CREATE OR REPLACE FUNCTION public.company_executable_plans_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_executable_plans is append-only; % is forbidden', TG_OP
        USING ERRCODE = '55000';
END;
$$;

REVOKE ALL ON FUNCTION public.company_executable_plans_forbid_mutation() FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_workbench_helper_versions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_workbench_helper_versions is append-only; % is forbidden', TG_OP
        USING ERRCODE = '55000';
END;
$$;

REVOKE ALL ON FUNCTION public.company_workbench_helper_versions_forbid_mutation() FROM PUBLIC;
