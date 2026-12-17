-- Preserve the immutable bytes/checksum of migration 20260730080000 while
-- advancing its company-erasure behavior through a forward-only migration.
-- PostgreSQL can execute child-row cascade triggers before the parent row is
-- absent, so trigger depth is the reliable signal for an FK-driven delete.

CREATE OR REPLACE FUNCTION public.company_os_region_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_os_region_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_os_region_events_forbid_mutation() FROM PUBLIC;
