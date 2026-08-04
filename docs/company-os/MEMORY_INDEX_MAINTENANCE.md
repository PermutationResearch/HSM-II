# Memory index maintenance

Decision record for `hsm-memory-vector-index-bloat-gf7` (2026-08-04). The write-side
fixes landed earlier under the same bead (`ffde99b`: `updated_at DESC` ordering on
`idx_company_memory_company_scope`, `idx_memory_latest` dropped so `is_latest` flips
can be HOT). This document records the *operational* half: index bloat that VACUUM
can never reclaim.

## The failure shape, twice measured

Postgres B-tree/GIN/ivfflat indexes do not shrink when rows are deleted; only
`REINDEX` (or `VACUUM FULL`) compacts them. On the dev database this produced, twice:

| date       | table          | heap        | indexes | live tuples |
|------------|----------------|-------------|---------|-------------|
| 2026-07-31 | memory_chunks  | 8 KB        | 51 MB   | 0           |
| 2026-08-04 | memory_chunks  | 8 KB        | 113 MB  | 2           |

The mechanism is bulk churn: benchmark/eval companies ingest tens of thousands of
chunks, the companies are deleted (cascade), autovacuum returns the heap to a single
page — and the vector + FTS indexes keep every page they ever grew. On 2026-08-04,
`REINDEX TABLE CONCURRENTLY memory_chunks` reclaimed 113 MB → 1.4 MB.

## The decision

**Reindexing is an operator runbook action, not an automated janitor.**
`REINDEX CONCURRENTLY` needs transient disk ≈ the index being rebuilt and can fail
half-done under ENOSPC (leaving `*_ccnew` invalid indexes); this machine runs
chronically near-full, so a timer that reindexes 300 MB structures unattended is a
worse failure mode than the bloat. Instead:

1. **Detection query** (run when the database feels large; add to any health sweep):

   ```sql
   SELECT s.relname,
          pg_size_pretty(pg_relation_size(s.relid))  AS heap,
          pg_size_pretty(pg_indexes_size(s.relid))   AS indexes,
          s.n_live_tup
   FROM pg_stat_user_tables s
   WHERE s.relname IN ('company_memory_entries_stored', 'memory_chunks', 'memory_artifacts')
     AND pg_indexes_size(s.relid) > 3 * greatest(pg_relation_size(s.relid), 8192);
   ```

   Any row returned means an index set is more than 3x its heap — churned, not big.

2. **Remediation** (per offending table, during a quiet window):

   ```sql
   REINDEX TABLE CONCURRENTLY memory_chunks;
   ```

   Check free disk first: the rebuild transiently doubles the largest index on the
   table. If a previous attempt failed, look for and drop `*_ccnew` invalid indexes
   (`SELECT indexrelid::regclass FROM pg_index WHERE NOT indisvalid`).

3. **Benchmark hygiene** (prevention): eval/benchmark ingests that create throwaway
   companies (`hsm_full_blend_gate` and friends) are the bloat source. After deleting
   a bulk-ingest company, reindex `memory_chunks` in the same session — the cost is
   trivial right then, and it never accumulates.

## Standing observation, not yet a decision

`idx_company_memory_embedding_vec` (294 MB, the largest index in the database) and
`idx_company_memory_fts` (55 MB) both showed `idx_scan = 0` on a long-lived instance
whose lexical indexes on the same table showed hundreds of scans. For the vector
index this is expected wherever no embedder is configured (the dense channel never
executes), and dense queries that do run combine a company filter with an
approximate-NN ordering that the planner may satisfy without the index. **Do not
drop it on this evidence** — an embedder-enabled deployment may scan it — but any
future capacity work on `company_memory_entries_stored` should start by re-checking
`pg_stat_user_indexes.idx_scan` there: a 294 MB structure that write-amplifies every
insert deserves to prove it earns reads.
