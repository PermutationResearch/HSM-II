-- Bead hsm-memory-vector-index-bloat-gf7: make the memory supersede write
-- heap-only again.
--
-- The supersede path is a single-column write —
--   UPDATE company_memory_entries SET is_latest = false WHERE id=$1 AND company_id=$2
--   (src/company_os/context_repo.rs:458,:596,:604, company_memory.rs:1203,
--    canonical_promotion.rs)
-- — and it was the most expensive write in the schema, because is_latest was
-- indexed. An UPDATE that changes an indexed column can never be a heap-only
-- tuple, so flipping one boolean rewrote the row into all twenty indexes,
-- including a 224 MB ivfflat vector index and a GIN index over the whole
-- document body. A centroid comparison and a token-per-word GIN insert, to
-- change true to false.
--
-- The obvious remedy was to move the latest-pointer into a side table. Measured
-- first, and it is not needed. idx_memory_latest is
-- (company_id, is_latest) WHERE is_latest = true, and on the live database:
--
--   is_latest = true    121174 rows   100.0%
--   is_latest = false        0 rows     0.0%
--   idx_memory_latest   idx_scan = 0, 1472 kB
--
-- The index carries every row, so it is not selective — it is a more expensive
-- duplicate of idx_company_memory_company — and nothing has scanned it in this
-- stats window. Dropping it is strictly better than building a side table: it
-- costs no schema reshaping, no call-site changes, and does not disturb the
-- auto-updatable view added in 20260801070000.
--
-- is_latest appears in exactly one index, as both a key column and the partial
-- predicate, so this drop removes it from the index set entirely. A column that
-- appears ONLY in a partial index predicate still blocks HOT — measured
-- separately at 0.0% vs 82.1% — so removing the whole index, not just the key
-- column, is what matters.
--
-- Measured effect on the supersede shape (200 rows, 2000 single-column updates,
-- fillfactor 85, own transaction each):
--
--   with (company_id, is_latest) WHERE is_latest      0.0% HOT
--   without it                                       82.1% HOT
--
-- Index count falls 20 -> 19, which every remaining non-HOT write also benefits
-- from, since each one pays every index on the table.
--
-- Reads lose nothing: queries filtering is_latest = true retain
-- idx_company_memory_company (company_id) and
-- idx_company_memory_company_scope (company_id, scope, updated_at DESC) from
-- 20260801080000 to narrow with, and then apply is_latest as a heap filter that
-- currently excludes no rows at all.
--
-- DDL targets the base table: company_memory_entries is a view as of 20260801070000.

DROP INDEX IF EXISTS idx_memory_latest;

DO $$
DECLARE
    offending TEXT;
    index_count INTEGER;
BEGIN
    -- is_latest must appear in no index on the table, as a key column OR inside
    -- a partial predicate. Either one reinstates the write amplification.
    SELECT string_agg(DISTINCT index_class.relname, ', ') INTO offending
      FROM pg_index idx
      JOIN pg_class index_class ON index_class.oid = idx.indexrelid
     WHERE idx.indrelid = 'public.company_memory_entries_stored'::regclass
       AND (
             EXISTS (
               SELECT 1 FROM pg_attribute att
                WHERE att.attrelid = idx.indrelid
                  AND att.attnum = ANY (idx.indkey)
                  AND att.attname = 'is_latest'
             )
             OR COALESCE(pg_get_expr(idx.indpred, idx.indrelid), '') LIKE '%is_latest%'
           );

    IF offending IS NOT NULL THEN
        RAISE EXCEPTION
            'is_latest must not be indexed on company_memory_entries_stored (found in: %)',
            offending;
    END IF;

    SELECT count(*) INTO index_count
      FROM pg_index WHERE indrelid = 'public.company_memory_entries_stored'::regclass;
    IF index_count <> 19 THEN
        RAISE EXCEPTION
            'company_memory_entries_stored index count is % (expected 19 after this drop)',
            index_count;
    END IF;
END
$$;
