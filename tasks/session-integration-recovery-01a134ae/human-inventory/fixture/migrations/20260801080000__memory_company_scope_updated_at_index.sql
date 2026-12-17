-- Bead hsm-company-retention-policies-unenforced-bil / hsm-memory-vector-index-bloat-gf7:
-- give the dominant memory read its ordering from the index instead of a sort.
--
-- The retention view added in 20260801070000 costs about 5 microseconds per row
-- examined, because company_retention_cutoff is correlated on m.company_id and
-- is therefore evaluated per row. That cost is only visible on reads that
-- examine many rows -- and the read that examines the most rows was doing so
-- for an unrelated reason: no index supplied its ordering, so it fetched every
-- matching row and sorted.
--
-- The real read shapes in src/company_os are dominated by updated_at DESC, not
-- created_at:
--
--   WHERE company_id=$1 AND scope='shared'                    ORDER BY updated_at DESC LIMIT 8
--   WHERE company_id=$1 AND scope='shared'                    ORDER BY updated_at DESC LIMIT 12
--   WHERE company_id=$1 AND scope='agent' AND company_agent_id=$2
--                                                             ORDER BY updated_at DESC LIMIT $3
--
-- idx_company_memory_company_scope was (company_id, scope): it served the WHERE
-- and nothing else, so PostgreSQL bitmap-scanned every row for the company and
-- top-N sorted them to return twelve.
--
-- Extending that index rather than adding one keeps the index count at 20. That
-- matters on this table more than most: company_memory_entries_stored carries a
-- 224 MB ivfflat vector index and a GIN full-text index, so every additional
-- index is paid on every non-HOT write, and every write here is already
-- non-HOT (the edit path touches title/body/summary_*, which are inside the FTS
-- expression; the supersede path touches is_latest, which is indexed). Adding
-- updated_at to a b-tree therefore introduces no new HOT blocking -- there is
-- no HOT left to lose -- and no new index to maintain.
--
-- Measured on the live 48,307-row company, through the retention view:
--
--   (company_id, scope)                      229.120 ms   bitmap scan 48,387 rows -> top-N sort
--   (company_id, scope, updated_at DESC)       0.202 ms   index scan, 12 rows examined
--
-- The retention filter's per-row cost falls out with it: the query now applies
-- the cutoff twelve times rather than 48,387 times. The missing index and the
-- filter's cost were the same problem.
--
-- DDL targets the base table, per 20260801070000 -- company_memory_entries is
-- now a view and cannot take an index.

DROP INDEX IF EXISTS idx_company_memory_company_scope;

CREATE INDEX idx_company_memory_company_scope
    ON company_memory_entries_stored (company_id, scope, updated_at DESC);

DO $$
DECLARE
    index_count INTEGER;
    key_columns TEXT;
BEGIN
    SELECT count(*) INTO index_count
      FROM pg_index WHERE indrelid = 'public.company_memory_entries_stored'::regclass;
    IF index_count <> 20 THEN
        RAISE EXCEPTION
            'company_memory_entries_stored index count changed to % (expected 20); this table pays every index on every write',
            index_count;
    END IF;

    SELECT string_agg(att.attname, ',' ORDER BY key.ord) INTO key_columns
      FROM pg_index idx
      JOIN pg_class index_class ON index_class.oid = idx.indexrelid
      CROSS JOIN LATERAL unnest(idx.indkey) WITH ORDINALITY AS key(attnum, ord)
      JOIN pg_attribute att ON att.attrelid = idx.indrelid AND att.attnum = key.attnum
     WHERE index_class.relname = 'idx_company_memory_company_scope';

    IF key_columns IS DISTINCT FROM 'company_id,scope,updated_at' THEN
        RAISE EXCEPTION
            'idx_company_memory_company_scope key columns are %, expected company_id,scope,updated_at',
            COALESCE(key_columns, 'missing');
    END IF;
END
$$;
