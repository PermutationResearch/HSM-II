-- Every checkpoint and projection-repair receipt needs a stable retry
-- identity.  A few typed lanes historically relied on the receipt table's
-- NOT NULL constraint, which allowed replay/projection work to happen before
-- the request was rejected.  Install the same fail-closed entry guard on all
-- record/rebuild APIs without changing their existing bodies or privileges.

DO $$
DECLARE
    target RECORD;
    definition TEXT;
    marker TEXT := E'\nBEGIN';
    marker_position INTEGER;
    replacement TEXT;
BEGIN
    FOR target IN
        SELECT proc.oid,
               proc.proname
          FROM pg_catalog.pg_proc AS proc
          JOIN pg_catalog.pg_namespace AS namespace
            ON namespace.oid = proc.pronamespace
          JOIN pg_catalog.pg_language AS language
            ON language.oid = proc.prolang
         WHERE namespace.nspname = 'public'
           AND proc.prokind = 'f'
           AND language.lanname = 'plpgsql'
           AND (proc.proname LIKE 'company_record_%'
                OR proc.proname LIKE 'company_rebuild_%')
           AND 'p_request_id' = ANY(COALESCE(
               proc.proargnames, ARRAY[]::TEXT[]
           ))
    LOOP
        definition := pg_catalog.pg_get_functiondef(target.oid);

        -- Existing lanes already perform this check.  Do not stack another
        -- guard when a later migration is applied to a partially upgraded
        -- database or when this migration is replayed by a fixture.
        IF definition LIKE '%p_request_id IS NULL%' THEN
            CONTINUE;
        END IF;

        marker_position := strpos(definition, marker);
        IF marker_position = 0 THEN
            RAISE EXCEPTION 'cannot locate repair BEGIN for %', target.proname;
        END IF;

        replacement := format(
            E'\nBEGIN\n    IF p_request_id IS NULL THEN\n'
            || E'        RAISE EXCEPTION %L\n'
            || E'            USING ERRCODE = ''not_null_violation'';\n'
            || E'    END IF;',
            target.proname || ' request_id is required'
        );
        definition := substr(definition, 1, marker_position - 1)
            || replacement
            || substr(definition, marker_position + length(marker));
        EXECUTE definition;
    END LOOP;
END
$$;

COMMENT ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only projection repair dispatcher; request_id is mandatory before any typed repair or receipt work.';
