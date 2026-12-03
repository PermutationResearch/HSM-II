-- PEEK-style orientation cache for recurring Company OS contexts.
-- Context maps are compact company_memory_entries rows injected before ordinary memory.

ALTER TABLE company_memory_entries DROP CONSTRAINT IF EXISTS company_memory_entries_artifact_type_chk;

ALTER TABLE company_memory_entries
    ADD CONSTRAINT company_memory_entries_artifact_type_chk CHECK (
        artifact_type IN ('general', 'playbook', 'kpi', 'policy_snippet', 'briefing', 'runbook', 'context_map')
    );

COMMENT ON COLUMN company_memory_entries.artifact_type IS
    'Pre-compiled artifact class for retrieval (playbook, kpi, policy_snippet, briefing, runbook, context_map), separate from broadcast kind.';
