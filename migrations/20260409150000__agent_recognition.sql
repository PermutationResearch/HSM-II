-- Cross-tier agent recognition: agents can explicitly acknowledge peers for good work.
-- This feeds the intelligence signal log and surfaces in the DRI/snapshot layer.

ALTER TABLE run_feedback_events
    ADD COLUMN target_company_agent_id UUID REFERENCES company_agents(id) ON DELETE SET NULL;

CREATE INDEX idx_run_feedback_target_agent ON run_feedback_events (target_company_agent_id)
    WHERE target_company_agent_id IS NOT NULL;

-- Widen kind check to include 'recognition' (distinct from human 'praise')
ALTER TABLE run_feedback_events DROP CONSTRAINT run_feedback_kind_chk;
ALTER TABLE run_feedback_events ADD CONSTRAINT run_feedback_kind_chk CHECK (
    kind IN ('comment', 'correction', 'blocker', 'praise', 'recognition')
);
