-- Operator-facing dream/episodic artifact types for intelligence/dreams API.

ALTER TABLE company_memory_entries DROP CONSTRAINT IF EXISTS company_memory_entries_artifact_type_chk;
ALTER TABLE company_memory_entries
    ADD CONSTRAINT company_memory_entries_artifact_type_chk CHECK (
        artifact_type IN (
            'general', 'playbook', 'kpi', 'policy_snippet', 'briefing', 'runbook',
            'insight', 'cxo_brief', 'episodic_summary', 'reflection', 'dream'
        )
    );
