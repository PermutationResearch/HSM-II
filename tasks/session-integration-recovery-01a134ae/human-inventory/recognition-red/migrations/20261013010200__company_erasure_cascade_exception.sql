-- Company deletion must be able to erase every append-only ledger it cascades
-- into (review R2 / audit F#11, follow-up to 20261013010100).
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
--
-- This runs after every guard defined on main up to 20261012010000, on fresh
-- and on existing databases alike, so it also covers guards that later
-- migrations re-created without an exception. Three are named deliberately and
-- asserted below:
--   * company_extension_effect_challenge_guard: 20261009010000 re-created it
--     with a plain `RAISE` for every DELETE.
--   * runtime_policy_rollout_history_immutable (20261010040000): its only
--     exception is "the company row is gone", with no trigger-depth check.
--   * memory_remove_linked_capture (20261010020000) is not an append-only guard
--     but raises SQLSTATE 23503 when a capture lineage still backs another
--     memory entry. During the company cascade both entries are being erased,
--     yet whichever is deleted first sees the other still present and raises,
--     so a company whose captures are shared between entries could not be
--     deleted. During erasure it returns early; the company's captures, chunks
--     and source watches leave through their own company cascade.
--
-- The three company_bead_outbox child ledgers have no company_id column (they
-- reach companies through company_bead_outbox_operations), so the catalog loop
-- cannot use the shared helper for them. Their existing exception (the parent
-- company row is gone) is kept and the trigger-depth check is added explicitly.
--
-- Ported from fix/audit-tenant-security (20261006020200), renumbered after
-- main's migration head. Difference from the branch: the prepended check nests
-- the helper call under `IF TG_OP = 'DELETE'`, so OLD is never read on the
-- INSERT/UPDATE paths of guards that also fire there.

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

CREATE OR REPLACE FUNCTION company_bead_outbox_events_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF pg_trigger_depth() > 1 THEN
            RETURN OLD;
        END IF;
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_operations operation
            JOIN companies company ON company.id = operation.company_id
            WHERE operation.id = OLD.operation_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_events is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_events is append-only';
END $$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION company_bead_outbox_attempts_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF pg_trigger_depth() > 1 THEN
            RETURN OLD;
        END IF;
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_operations operation
            JOIN companies company ON company.id = operation.company_id
            WHERE operation.id = OLD.operation_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_attempts is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_attempts is append-only';
END $$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION company_bead_outbox_attempt_results_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF pg_trigger_depth() > 1 THEN
            RETURN OLD;
        END IF;
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_attempts attempt
            JOIN company_bead_outbox_operations operation
              ON operation.id = attempt.operation_id
            JOIN companies company ON company.id = operation.company_id
            WHERE attempt.id = OLD.attempt_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_attempt_results is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_attempt_results is append-only';
END $$ LANGUAGE plpgsql;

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
            || E'    -- Company erasure exception (20261013010200).\n'
            || E'    IF TG_OP = ''DELETE'' THEN\n'
            || E'        IF public.company_erasure_cascade_permits(OLD.company_id) THEN\n'
            || E'            RETURN OLD;\n'
            || E'        END IF;\n'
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

-- The guards named in the header must have been reached by the loop. A miss
-- means the catalog criteria no longer describe them; fail loudly here rather
-- than leave a company that cannot be deleted.
DO $assert$
DECLARE
    missing text;
BEGIN
    SELECT string_agg(name, ', ' ORDER BY name)
      INTO missing
      FROM unnest(ARRAY[
               'company_extension_effect_challenge_guard',
               'memory_remove_linked_capture',
               'runtime_policy_rollout_history_immutable'
           ]) AS name
     WHERE NOT EXISTS (
               SELECT 1
                 FROM pg_proc fn
                WHERE fn.pronamespace = 'public'::regnamespace
                  AND fn.proname = name
                  AND fn.prosrc ~ 'company_erasure_cascade_permits')
    ;
    IF missing IS NOT NULL THEN
        RAISE EXCEPTION 'company erasure exception missing from: %', missing;
    END IF;
END
$assert$;
