-- Pre-step for 20260728010000, which is already applied and must stay
-- byte-identical to its SQLx ledger checksum. Its VCS owner normalization loop
-- issues ALTER SEQUENCE ... OWNER for every migration-owner company_vcs_%
-- sequence. PostgreSQL refuses that for a sequence linked to a table column
-- (serial or identity) unless the owner is already the target, so the loop only
-- succeeds when the catalog scan happens to return the table before its
-- sequence. On fresh least-privilege installs the scan order varies with plan
-- and pg_class layout, and company_vcs_rewind_events_id_seq can come first.
--
-- Moving the owning tables here carries their linked sequences with them, so
-- the loop never visits a linked sequence. Unlinked sequences and every other
-- VCS table are still normalized by 20260728010000 itself.
--
-- SQLx applies this version out of order on databases that already ran
-- 20260728010000. Their normalization is done, and later migrations own their
-- own VCS tables, so this step does nothing once that migration's
-- company_terminal_receipts table exists.

DO $$
DECLARE object RECORD;
BEGIN
    IF to_regclass('public.company_terminal_receipts') IS NOT NULL THEN
        RETURN;
    END IF;
    FOR object IN
        SELECT DISTINCT n.nspname,t.relname
          FROM pg_class t
          JOIN pg_namespace n ON n.oid=t.relnamespace
          JOIN pg_depend d ON d.refclassid='pg_class'::regclass
                          AND d.refobjid=t.oid
                          AND d.classid='pg_class'::regclass
                          AND d.deptype IN ('a','i')
          JOIN pg_class s ON s.oid=d.objid AND s.relkind='S'
         WHERE n.nspname='public' AND t.relname LIKE 'company_vcs_%'
           AND t.relkind IN ('r','p')
           AND t.relowner=(SELECT oid FROM pg_roles WHERE rolname='hsm_company_migration_owner')
         ORDER BY t.relname
    LOOP
        EXECUTE format('ALTER TABLE %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
    END LOOP;
END $$;
