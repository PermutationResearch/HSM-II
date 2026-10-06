-- Company deletion must be able to erase every append-only ledger it cascades
-- into (review R2 / audit F#11, follow-up to 20261006020100).
--
-- Many append-only ledgers refuse DELETE in a BEFORE DELETE row trigger with no
-- exception for the company's own deletion, while their company FK (directly
-- or through a parent) is ON DELETE CASCADE. Deleting a company that had ever
-- written one of them failed. 20260730090000 established the exception: a
-- DELETE issued by another trigger (an FK cascade runs inside the RI trigger)
-- or after the company row is gone is the company's erasure; a direct DELETE
-- of a live company's row is still refused.
--
-- The guarded functions are taken from the catalog, not listed by hand: every
-- plpgsql function used by a BEFORE DELETE row trigger on a table that
-- `DELETE FROM companies` reaches through ON DELETE CASCADE foreign keys, that
-- raises, and that does not already carry a cascade exception. Each keeps its
-- exact body, attributes and owner; the exception is prepended as one call to
-- a shared helper, so the policy lives in one place.

CREATE OR REPLACE FUNCTION public.company_erasure_cascade_permits(p_company_id uuid)
RETURNS boolean
LANGUAGE sql
STABLE
SET search_path = pg_catalog, public
AS $$
    -- Evaluated inside a BEFORE DELETE trigger: depth 1 is a direct DELETE;
    -- a depth above 1 means another trigger (the FK cascade) issued it.
    SELECT pg_catalog.pg_trigger_depth() > 1
        OR NOT EXISTS (SELECT 1 FROM public.companies WHERE id = p_company_id)
$$;

COMMENT ON FUNCTION public.company_erasure_cascade_permits(uuid) IS
    'True when a row DELETE is part of erasing its company (FK cascade from companies, or the company is already gone). Shared by append-only ledger guards.';

GRANT EXECUTE ON FUNCTION public.company_erasure_cascade_permits(uuid) TO PUBLIC;

DO $migration$
DECLARE
    guarded record;
    definition text;
    body text;
    patched_body text;
    patched_definition text;
    guarded_count integer := 0;
BEGIN
    FOR guarded IN
        WITH RECURSIVE cascaded(relid) AS (
            SELECT con.conrelid
              FROM pg_constraint con
             WHERE con.contype = 'f'
               AND con.confrelid = 'public.companies'::regclass
               AND con.confdeltype = 'c'
            UNION
            SELECT con.conrelid
              FROM pg_constraint con
              JOIN cascaded parent ON con.confrelid = parent.relid
             WHERE con.contype = 'f'
               AND con.confdeltype = 'c'
        ),
        delete_guards AS (
            SELECT DISTINCT trg.tgfoid AS fn_oid
              FROM pg_trigger trg
              JOIN cascaded c ON c.relid = trg.tgrelid
             WHERE NOT trg.tgisinternal
               AND (trg.tgtype & 1) = 1      -- FOR EACH ROW
               AND (trg.tgtype & 2) = 2      -- BEFORE
               AND (trg.tgtype & 8) = 8      -- DELETE
        )
        SELECT fn.oid, fn.oid::regprocedure AS signature, fn.prosrc
          FROM delete_guards g
          JOIN pg_proc fn ON fn.oid = g.fn_oid
          JOIN pg_language lang ON lang.oid = fn.prolang AND lang.lanname = 'plpgsql'
         WHERE fn.prosrc ~* '\mraise\M'
           AND fn.prosrc !~* 'pg_trigger_depth'
           AND fn.prosrc !~* 'company_erasure_cascade_permits'
           -- Every trigger using the function is a row trigger on a table
           -- with a company_id column, so OLD.company_id is always defined.
           AND NOT EXISTS (
               SELECT 1
                 FROM pg_trigger other
                WHERE other.tgfoid = fn.oid
                  AND NOT other.tgisinternal
                  AND ((other.tgtype & 1) = 0
                       OR NOT EXISTS (
                           SELECT 1 FROM pg_attribute col
                            WHERE col.attrelid = other.tgrelid
                              AND col.attname = 'company_id'
                              AND NOT col.attisdropped))
           )
         ORDER BY fn.oid::regprocedure::text
    LOOP
        definition := pg_get_functiondef(guarded.oid);
        body := rtrim(guarded.prosrc, E' \t\r\n');
        IF right(body, 1) <> ';' THEN
            body := body || E'\n;';
        END IF;
        patched_body := E'\nBEGIN\n'
            || E'    -- Company erasure exception (20261006020200).\n'
            || E'    IF TG_OP = ''DELETE'' AND public.company_erasure_cascade_permits(OLD.company_id) THEN\n'
            || E'        RETURN OLD;\n'
            || E'    END IF;\n'
            || body
            || E'\nEND;\n';
        patched_definition := replace(
            definition,
            '$function$' || guarded.prosrc || '$function$',
            '$function$' || patched_body || '$function$'
        );
        IF patched_definition = definition THEN
            RAISE EXCEPTION 'could not locate the body of % to add the company erasure exception',
                guarded.signature;
        END IF;
        EXECUTE patched_definition;
        guarded_count := guarded_count + 1;
    END LOOP;
    RAISE NOTICE 'company erasure exception added to % append-only guard functions', guarded_count;
END
$migration$;
