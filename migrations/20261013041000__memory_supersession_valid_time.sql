-- Valid time for superseded memory.
--
-- company_memory_entries already carries valid_from/valid_to, but supersession
-- only flipped is_latest, so an as-of query could not tell when a replaced fact
-- stopped holding. Writers now say what kind of supersession they mean, recorded
-- on the existing `supersedes` edge as metadata.supersession:
--
--   change      the world changed at metadata.effective_at; the predecessor's
--               valid_to is narrowed to that instant
--   correction  the predecessor was never true; it never appears in as-of results
--   (absent)    unspecified; for as-of queries the predecessor ends when its
--               successor was recorded
--
-- No column is added: memory entries and edges are projections of whole-row
-- to_jsonb snapshots, and a new column would drift every existing row from its
-- ledger. Design: claudedocs/2026-10-13-memory-valid-time-design.md.

-- Verified rows stay immutable except that a superseding write may narrow
-- valid_to in the same statement that clears is_latest.
CREATE OR REPLACE FUNCTION public.memory_verified_content_immutable() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    exempt CONSTANT TEXT[] := ARRAY['embedding_json','embedding_vec','embedding_space',
        'embedding_surface','embedding_source_digest','updated_at','is_latest',
        'supersedes_memory_id','valid_to'];
BEGIN
    IF NOT EXISTS(SELECT 1 FROM memory_revs WHERE company_id=OLD.company_id AND memory_id=OLD.id) THEN
        RETURN NEW;
    END IF;
    IF (to_jsonb(NEW) - exempt) IS DISTINCT FROM (to_jsonb(OLD) - exempt) THEN
        RAISE EXCEPTION 'verified memory content is immutable; append and review a successor revision';
    END IF;
    IF NEW.valid_to IS DISTINCT FROM OLD.valid_to
       AND NOT (OLD.is_latest AND NOT NEW.is_latest
                AND NEW.valid_to IS NOT NULL
                AND (OLD.valid_to IS NULL OR NEW.valid_to < OLD.valid_to)) THEN
        RAISE EXCEPTION 'verified memory validity may only be narrowed by the write that supersedes it';
    END IF;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION public.memory_verified_content_immutable() FROM PUBLIC;

-- New and updated rows must have a non-negative window. Existing rows are not
-- scanned here; VALIDATE CONSTRAINT separately after measuring violations.
ALTER TABLE public.company_memory_entries_stored
    ADD CONSTRAINT company_memory_entries_valid_window_chk
    CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_from <= valid_to) NOT VALID;

-- Whether a superseded memory still held at p_as_of, judged from its incoming
-- `supersedes` edges. A correction hides it for every instant; otherwise it
-- ends at the earliest change's effective_at or, for unspecified edges, at the
-- successor's recording time. Without any edge there is no evidence it held,
-- so it stays hidden, as is_latest=false always did.
CREATE FUNCTION public.company_memory_superseded_visible_at(
    p_company_id UUID, p_memory_id UUID, p_as_of TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path = pg_catalog, public AS $$
    SELECT NOT EXISTS (
               SELECT 1 FROM public.memory_edges AS edge
                WHERE edge.company_id = p_company_id
                  AND edge.to_memory_id = p_memory_id
                  AND edge.relation_type = 'supersedes'
                  AND edge.metadata->>'supersession' = 'correction')
       AND COALESCE((
               SELECT min(CASE
                          WHEN edge.metadata->>'supersession' = 'change'
                               AND edge.metadata ? 'effective_at'
                          THEN (edge.metadata->>'effective_at')::timestamptz
                          ELSE successor.created_at
                      END) > p_as_of
                 FROM public.memory_edges AS edge
                 JOIN public.company_memory_entries AS successor
                   ON successor.id = edge.from_memory_id
                  AND successor.company_id = edge.company_id
                WHERE edge.company_id = p_company_id
                  AND edge.to_memory_id = p_memory_id
                  AND edge.relation_type = 'supersedes'), FALSE)
$$;

-- The single as-of predicate for memory retrieval. Windows are half-open,
-- [valid_from, valid_to). With p_as_of NULL it keeps the old meaning:
-- p_resolve_supersession filters to is_latest and validity is not consulted.
-- With p_as_of set, p_resolve_supersession returns the version that held at
-- that instant instead of the version that is latest now.
CREATE FUNCTION public.company_memory_visible_at(
    p_company_id UUID, p_memory_id UUID, p_is_latest BOOLEAN,
    p_valid_from TIMESTAMPTZ, p_valid_to TIMESTAMPTZ,
    p_as_of TIMESTAMPTZ, p_resolve_supersession BOOLEAN
) RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path = pg_catalog, public AS $$
    SELECT CASE
        WHEN p_as_of IS NULL THEN (NOT p_resolve_supersession OR p_is_latest)
        WHEN p_valid_from IS NOT NULL AND p_valid_from > p_as_of THEN FALSE
        WHEN p_valid_to IS NOT NULL AND p_valid_to <= p_as_of THEN FALSE
        WHEN NOT p_resolve_supersession OR p_is_latest THEN TRUE
        ELSE public.company_memory_superseded_visible_at(p_company_id, p_memory_id, p_as_of)
    END
$$;

-- Both are SECURITY INVOKER read predicates: row-level security on the tables
-- they read still applies to the caller, so every role that searches memory
-- may call them.
GRANT EXECUTE ON FUNCTION public.company_memory_superseded_visible_at(UUID, UUID, TIMESTAMPTZ) TO PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_memory_visible_at(UUID, UUID, BOOLEAN, TIMESTAMPTZ, TIMESTAMPTZ, TIMESTAMPTZ, BOOLEAN) TO PUBLIC;
