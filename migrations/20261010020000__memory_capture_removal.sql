-- Eligible projection removal must not leave a separately retrievable capture.
-- Immutable memory_revs and governance history are deliberately retained.
CREATE FUNCTION public.memory_remove_linked_capture() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    capture_ids uuid[] := ARRAY[]::uuid[];
    previous_ids uuid[];
BEGIN
    -- Lock and rescan to close child-insertion races. A locked parent's FK cannot
    -- accept a new child until this transaction commits (and then it is absent).
    LOOP
        previous_ids := capture_ids;
        WITH RECURSIVE captures AS (
            SELECT id FROM public.memory_artifacts
             WHERE company_id = OLD.company_id
               AND (memory_id = OLD.id OR id = OLD.primary_artifact_id)
            UNION
            SELECT child.id FROM public.memory_artifacts child
            JOIN captures parent ON child.parent_artifact_id = parent.id
            WHERE child.company_id = OLD.company_id
        )
        SELECT COALESCE(array_agg(id ORDER BY id), ARRAY[]::uuid[])
          INTO capture_ids FROM captures;
        PERFORM id FROM public.memory_artifacts
         WHERE company_id = OLD.company_id AND id = ANY(capture_ids)
         ORDER BY id FOR UPDATE;
        EXIT WHEN capture_ids = previous_ids;
    END LOOP;

    -- A shared source must not be silently erased from another current claim.
    IF EXISTS (
        SELECT 1 FROM public.memory_artifacts a
        JOIN public.company_memory_entries_stored m
          ON m.company_id = OLD.company_id
         AND (m.id = a.memory_id OR m.primary_artifact_id = a.id)
        WHERE a.company_id = OLD.company_id AND a.id = ANY(capture_ids)
          AND m.id <> OLD.id
    ) THEN
        RAISE EXCEPTION 'capture lineage still backs another memory entry'
            USING ERRCODE = '23503';
    END IF;

    -- Leaving an enabled source watch would recapture withdrawn material.
    DELETE FROM public.company_memory_source_watches
     WHERE company_id = OLD.company_id AND latest_artifact_id = ANY(capture_ids);
    -- Chunk FK cascades remove text, summaries and embeddings. Deleting whole
    -- capture rows removes source URI, job_payload, raw and redacted text too.
    DELETE FROM public.memory_artifacts
     WHERE company_id = OLD.company_id AND id = ANY(capture_ids);
    IF TG_OP = 'UPDATE' THEN RETURN NEW; END IF;
    RETURN OLD;
END $$;
REVOKE ALL ON FUNCTION public.memory_remove_linked_capture() FROM PUBLIC;
CREATE TRIGGER memory_remove_linked_capture
    BEFORE DELETE ON public.company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION public.memory_remove_linked_capture();
CREATE TRIGGER memory_withdraw_linked_capture
    BEFORE UPDATE OF valid_to ON public.company_memory_entries_stored
    FOR EACH ROW
    WHEN (NEW.valid_to IS NOT NULL AND NEW.valid_to <= now()
          AND NEW.valid_to IS DISTINCT FROM OLD.valid_to)
    EXECUTE FUNCTION public.memory_remove_linked_capture();
