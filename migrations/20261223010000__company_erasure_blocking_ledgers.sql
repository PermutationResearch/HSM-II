-- Company deletion must also reach the tenant ledgers that only pointed at it
-- (follow-up to 20261013010200).
--
-- That migration taught every append-only guard that `DELETE FROM companies`
-- cascades into to let the company's own erasure through. Some forty-five
-- tenant tables were outside its reach: they carry a company_id and reference the
-- company, or a row that is erased with it, but no ON DELETE CASCADE leads to
-- them. A company that had used one of them could not be deleted at all. That
-- includes ordinary use: every admitted agent run writes
-- agent_run_guardrail_contracts and agent_run_budget_usage.
--
-- 1. Each such table gets a cascading company foreign key. A direct cascade is
--    needed: PostgreSQL runs the companies cascades before it checks the
--    restricting keys between the rows they erased.
-- 2. The delete guards of those tables get the shared exception, exactly as in
--    20261013010200. A direct DELETE of a live company's row is still refused.
--
-- The tables are taken from the catalog, on fresh and existing databases alike.
-- company_verified_platform_operations has no company_id and is not touched: it
-- records what the platform's own operators did, possibly to other companies.

DO $migration$
DECLARE
    ledger record;
    guarded record;
    old_key record;
    definition text;
    body text;
    patched_body text;
    patched_definition text;
    found_any boolean := true;
BEGIN
    -- A table that is erased now has children that were not reached before, so
    -- this repeats until every tenant table that points into the cascade is in it.
    WHILE found_any LOOP
    found_any := false;
    FOR ledger IN
        WITH RECURSIVE cascaded(relid) AS (
            SELECT 'public.companies'::regclass::oid
            UNION
            SELECT con.conrelid
              FROM pg_constraint con
              JOIN cascaded parent ON con.confrelid = parent.relid
             WHERE con.contype = 'f' AND con.confdeltype = 'c'
        )
        SELECT DISTINCT cls.oid, cls.oid::regclass AS name, cls.relname
          FROM pg_constraint con
          JOIN pg_class cls ON cls.oid = con.conrelid
          JOIN pg_attribute col ON col.attrelid = cls.oid
                               AND col.attname = 'company_id' AND NOT col.attisdropped
         WHERE con.contype = 'f'
           AND con.confdeltype IN ('a', 'r')
           AND con.confrelid IN (SELECT relid FROM cascaded)
           AND con.conrelid NOT IN (SELECT relid FROM cascaded)
         ORDER BY cls.relname
    LOOP
        FOR old_key IN
            SELECT con.conname
              FROM pg_constraint con
              JOIN pg_attribute col ON col.attrelid = con.conrelid AND col.attname = 'company_id'
             WHERE con.contype = 'f' AND con.conrelid = ledger.oid
               AND con.confrelid = 'public.companies'::regclass
               AND con.conkey = ARRAY[col.attnum]
        LOOP
            EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I', ledger.name, old_key.conname);
        END LOOP;
        EXECUTE format(
            'ALTER TABLE %s ADD CONSTRAINT %I FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE',
            ledger.name, left(ledger.relname, 45) || '_company_erasure');
        found_any := true;
    END LOOP;
    END LOOP;

    FOR guarded IN
        WITH RECURSIVE cascaded(relid) AS (
            SELECT 'public.companies'::regclass::oid
            UNION
            SELECT con.conrelid
              FROM pg_constraint con
              JOIN cascaded parent ON con.confrelid = parent.relid
             WHERE con.contype = 'f' AND con.confdeltype = 'c'
        )
        SELECT DISTINCT fn.oid, fn.oid::regprocedure AS signature, fn.prosrc
          FROM pg_trigger trg
          JOIN cascaded ON cascaded.relid = trg.tgrelid
          JOIN pg_proc fn ON fn.oid = trg.tgfoid
          JOIN pg_language lang ON lang.oid = fn.prolang AND lang.lanname = 'plpgsql'
         WHERE NOT trg.tgisinternal
           AND (trg.tgtype & 11) = 11 -- FOR EACH ROW, BEFORE, DELETE
           AND fn.prosrc ~* '\mraise\M'
           AND fn.prosrc !~* 'pg_trigger_depth|company_erasure_cascade_permits'
           -- OLD.company_id must exist wherever the function is used.
           AND NOT EXISTS (
               SELECT 1 FROM pg_trigger other
                WHERE other.tgfoid = fn.oid AND NOT other.tgisinternal
                  AND ((other.tgtype & 1) = 0 OR NOT EXISTS (
                      SELECT 1 FROM pg_attribute col
                       WHERE col.attrelid = other.tgrelid
                         AND col.attname = 'company_id' AND NOT col.attisdropped)))
    LOOP
        definition := pg_get_functiondef(guarded.oid);
        body := rtrim(guarded.prosrc, E' \t\r\n');
        IF right(body, 1) <> ';' THEN
            body := body || E'\n;';
        END IF;
        patched_body := E'\nBEGIN\n'
            || E'    -- Company erasure exception (20261223010000).\n'
            || E'    IF TG_OP = ''DELETE'' THEN\n'
            || E'        IF public.company_erasure_cascade_permits(OLD.company_id) THEN\n'
            || E'            RETURN OLD;\n'
            || E'        END IF;\n'
            || E'    END IF;\n'
            || body
            || E'\nEND;\n';
        patched_definition := replace(definition,
            '$function$' || guarded.prosrc || '$function$',
            '$function$' || patched_body || '$function$');
        IF patched_definition = definition THEN
            RAISE EXCEPTION 'could not locate the body of % to add the company erasure exception',
                guarded.signature;
        END IF;
        EXECUTE patched_definition;
    END LOOP;
END
$migration$;

-- Onboarding receipts have no company_id; they leave with their session, which
-- every company created through onboarding has. Deleting a session by itself is
-- still refused once it has receipts, as the restricting key did.
ALTER TABLE public.company_passport_receipts
    DROP CONSTRAINT company_passport_receipts_session_id_fkey,
    ADD CONSTRAINT company_passport_receipts_session_id_fkey
        FOREIGN KEY (session_id) REFERENCES public.company_passport_sessions(id) ON DELETE CASCADE;

CREATE OR REPLACE FUNCTION public.company_passport_receipts_append_only_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND pg_trigger_depth() > 1 THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_passport_receipts is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END;
$$;

CREATE FUNCTION public.company_passport_session_keeps_receipts()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF pg_trigger_depth() = 1
       AND EXISTS (SELECT 1 FROM public.company_passport_receipts WHERE session_id = OLD.id) THEN
        RAISE EXCEPTION 'a company passport session with receipts cannot be deleted by itself'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN OLD;
END;
$$;

CREATE TRIGGER company_passport_session_keeps_receipts
BEFORE DELETE ON public.company_passport_sessions
FOR EACH ROW EXECUTE FUNCTION public.company_passport_session_keeps_receipts();
