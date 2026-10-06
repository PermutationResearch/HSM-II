-- Company deletion must be able to erase workbench helper versions (audit F#11).
--
-- 20261004060000 made company_workbench_helper_versions append-only with a
-- BEFORE DELETE trigger that refused every DELETE, while its company_id FK is
-- ON DELETE CASCADE. Deleting a company that had registered a helper therefore
-- failed with SQLSTATE 55000 and could never complete. The ledger stays
-- append-only for direct writes; only a cascade from the company's own
-- deletion may remove its rows. PostgreSQL can run the child-row cascade
-- before the parent row is invisible, so trigger depth identifies the
-- FK-driven delete (same pattern as 20260730090000).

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
