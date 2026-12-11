-- Memory admission compares a candidate against the latest rows for one
-- tenant/scope/agent/source key. The public company_memory_entries relation is
-- a retention view, so the index belongs on its company_memory_entries_stored
-- base table. Keeping is_latest partial avoids indexing superseded history and
-- leaves the existing scope/updated_at index available to context reads.
CREATE INDEX IF NOT EXISTS idx_company_memory_admission_source
    ON public.company_memory_entries_stored
       (company_id, scope, company_agent_id, source, updated_at DESC, id)
    WHERE is_latest = true;
