-- Memory instrument integrity — provenance (Productization Phase M0).
--
-- company_memory_entries already tracks lineage (version/is_latest/supersedes,
-- valid_from/to, source_type/uri) but NOT governance provenance: who/what
-- wrote a memory and under which policy. Without it you cannot do governed
-- forgetting (M2): "evict memories written under a deprecated policy" or
-- "this retrieval is stale because policy drifted" are unanswerable.
--
-- This is the memory analog of scorer_version stamping on company_eval_runs:
-- a memory is only trustworthy if you know the instrument/policy that produced
-- it. You cannot govern memory you cannot attribute.

ALTER TABLE company_memory_entries
    ADD COLUMN IF NOT EXISTS written_by      TEXT,   -- agent/persona slug or operator id that wrote this memory
    ADD COLUMN IF NOT EXISTS writer_model    TEXT,   -- model id that produced it (e.g. the LLM behind the agent)
    ADD COLUMN IF NOT EXISTS policy_version  TEXT,   -- memory/harness policy sha governing the write (drift unit)
    ADD COLUMN IF NOT EXISTS run_id          UUID;   -- agent_runs.run_id this memory was produced in (traceability)

COMMENT ON COLUMN company_memory_entries.policy_version IS
    'Memory-policy/harness sha at write time. Memories written under a different policy_version are STALE relative to the current policy and must be re-derived or evicted before trusted (M2). Mirrors company_eval_runs.scorer_version.';
COMMENT ON COLUMN company_memory_entries.written_by IS
    'Provenance: the agent/persona/operator that wrote this memory. Required for governed forgetting and retrieval-correctness review.';

-- Access pattern: trace/evict by run, and detect policy drift per company.
CREATE INDEX IF NOT EXISTS idx_company_memory_run
    ON company_memory_entries (company_id, run_id);
CREATE INDEX IF NOT EXISTS idx_company_memory_policy
    ON company_memory_entries (company_id, policy_version);
