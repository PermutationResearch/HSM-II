-- Forward repair: the operator-dream artifact migration replaced the constraint
-- without preserving context_map. Keep every currently supported artifact type.

ALTER TABLE company_memory_entries DROP CONSTRAINT IF EXISTS company_memory_entries_artifact_type_chk;
ALTER TABLE company_memory_entries
    ADD CONSTRAINT company_memory_entries_artifact_type_chk CHECK (
        artifact_type IN (
            'general', 'playbook', 'kpi', 'policy_snippet', 'briefing', 'runbook',
            'context_map', 'insight', 'cxo_brief', 'episodic_summary', 'reflection', 'dream'
        )
    );
