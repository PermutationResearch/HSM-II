-- Eval-pack recorded fixtures: pre-record LLM responses so eval runs are
-- byte-deterministic, free, and offline-runnable in CI.
--
-- Mechanism: the JSONB column is a list of `CacheRecord` entries (matching the
-- on-disk format defined in src/llm/eval_cache.rs). When an eval pack is
-- loaded with HSM_EVAL_CACHE_DIR set, the server preloads these records into
-- the disk cache. Subsequent eval runs hit the cache and never contact a real
-- LLM provider — pulling demo + CI runs from "burns tokens nightly" to
-- "free on every commit".
--
-- Idempotent: existing records are not overwritten on preload.

ALTER TABLE company_eval_packs
    ADD COLUMN IF NOT EXISTS recorded_fixtures JSONB NOT NULL DEFAULT '[]'::jsonb;

COMMENT ON COLUMN company_eval_packs.recorded_fixtures IS
    'Array of CacheRecord entries (see src/llm/eval_cache.rs) preloaded into the eval cache on pack load.';
