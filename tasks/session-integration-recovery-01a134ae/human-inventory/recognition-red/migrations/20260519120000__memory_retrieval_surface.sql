-- Retrieval partitions: business context + Nexus-style artifact taxonomy.

ALTER TABLE company_memory_entries
    ADD COLUMN IF NOT EXISTS context_key TEXT,
    ADD COLUMN IF NOT EXISTS artifact_type TEXT NOT NULL DEFAULT 'general';

ALTER TABLE company_memory_entries DROP CONSTRAINT IF EXISTS company_memory_entries_artifact_type_chk;
ALTER TABLE company_memory_entries
    ADD CONSTRAINT company_memory_entries_artifact_type_chk CHECK (
        artifact_type IN ('general', 'playbook', 'kpi', 'policy_snippet', 'briefing', 'runbook')
    );

CREATE INDEX IF NOT EXISTS idx_company_memory_context_key
    ON company_memory_entries(company_id, context_key)
    WHERE context_key IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_memory_artifact_type
    ON company_memory_entries(company_id, artifact_type);

COMMENT ON COLUMN company_memory_entries.context_key IS
    'Business context partition (e.g. sales, finance). First-class filter for retrieval; may also appear as tag ctx:<key>.';
COMMENT ON COLUMN company_memory_entries.artifact_type IS
    'Pre-compiled artifact class for retrieval (playbook, kpi, policy_snippet, …), separate from broadcast kind.';

ALTER TABLE memory_chunks
    ADD COLUMN IF NOT EXISTS context_key TEXT,
    ADD COLUMN IF NOT EXISTS artifact_type TEXT;

CREATE INDEX IF NOT EXISTS idx_memory_chunks_context_key
    ON memory_chunks(company_id, context_key)
    WHERE context_key IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_memory_chunks_artifact_type
    ON memory_chunks(company_id, artifact_type)
    WHERE artifact_type IS NOT NULL;
