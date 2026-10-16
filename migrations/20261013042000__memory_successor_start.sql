-- A successor starts holding where its predecessor stops.
--
-- 20261013041000 ends a superseded memory at its change's effective_at or, for
-- an unspecified supersession, when its successor was recorded. A successor
-- with no valid_from was still treated as holding at every earlier instant,
-- so an as-of query before the replacement returned both versions. Context
-- repo publishes and unspecified admissions write no valid_from, so this was
-- the common case.
--
-- With supersession resolved, a memory with no valid_from that supersedes
-- something now starts at the earliest such supersession: a change's
-- effective_at, otherwise its own recording time. A correction does not bound
-- the successor: the corrected fact never held, so the successor always did.

CREATE FUNCTION public.company_memory_successor_started_by(
    p_company_id UUID, p_memory_id UUID, p_as_of TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path = pg_catalog, public AS $$
    SELECT COALESCE((
               SELECT min(CASE
                          WHEN edge.metadata->>'supersession' = 'change'
                               AND edge.metadata ? 'effective_at'
                          THEN (edge.metadata->>'effective_at')::timestamptz
                          ELSE successor.created_at
                      END) <= p_as_of
                 FROM public.memory_edges AS edge
                 JOIN public.company_memory_entries AS successor
                   ON successor.id = edge.from_memory_id
                  AND successor.company_id = edge.company_id
                WHERE edge.company_id = p_company_id
                  AND edge.from_memory_id = p_memory_id
                  AND edge.relation_type = 'supersedes'
                  AND edge.metadata->>'supersession' IS DISTINCT FROM 'correction'), TRUE)
$$;

CREATE OR REPLACE FUNCTION public.company_memory_visible_at(
    p_company_id UUID, p_memory_id UUID, p_is_latest BOOLEAN,
    p_valid_from TIMESTAMPTZ, p_valid_to TIMESTAMPTZ,
    p_as_of TIMESTAMPTZ, p_resolve_supersession BOOLEAN
) RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path = pg_catalog, public AS $$
    SELECT CASE
        WHEN p_as_of IS NULL THEN (NOT p_resolve_supersession OR p_is_latest)
        WHEN p_valid_from IS NOT NULL AND p_valid_from > p_as_of THEN FALSE
        WHEN p_valid_to IS NOT NULL AND p_valid_to <= p_as_of THEN FALSE
        WHEN NOT p_resolve_supersession THEN TRUE
        WHEN p_valid_from IS NULL
             AND NOT public.company_memory_successor_started_by(p_company_id, p_memory_id, p_as_of)
        THEN FALSE
        WHEN p_is_latest THEN TRUE
        ELSE public.company_memory_superseded_visible_at(p_company_id, p_memory_id, p_as_of)
    END
$$;

GRANT EXECUTE ON FUNCTION public.company_memory_successor_started_by(UUID, UUID, TIMESTAMPTZ) TO PUBLIC;
