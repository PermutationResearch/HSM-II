-- =============================================================================
-- Workflow Contracts — Goal/Risk/Abort pre-execution declarations
-- =============================================================================
-- Every workflow must declare its intent before executing. The OS evaluates
-- abort conditions continuously and surfaces risks as foreground context.

-- Add contract to workflow states (immutable after creation)
ALTER TABLE company_workflow_states
    ADD COLUMN IF NOT EXISTS contract JSONB NOT NULL DEFAULT '{}';

-- Contract schema enforced at application level:
-- {
--   "goal": "string — what this workflow intends to accomplish",
--   "risks": [
--     { "id": "r1", "description": "string", "severity": "high|medium|low", "mitigation": "string" }
--   ],
--   "abort_conditions": [
--     { "id": "a1", "condition": "string — human-readable", "check": "string — evaluable expression or metric key", "threshold": any }
--   ],
--   "constraints": {
--     "max_duration_minutes": int,
--     "max_tool_calls": int,
--     "allowed_action_kinds": ["tool_execution", ...],
--     "forbidden_tools": ["tool_key", ...]
--   }
-- }

-- Contract violation log — immutable record of when contracts are breached
CREATE TABLE IF NOT EXISTS company_workflow_contract_violations (
    id              UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    workflow_id     UUID        NOT NULL REFERENCES company_workflow_states(id) ON DELETE CASCADE,
    company_id      UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    violation_kind  TEXT        NOT NULL,  -- 'abort_triggered' | 'risk_realized' | 'constraint_exceeded' | 'goal_drift'
    violation_ref   TEXT,                  -- references contract.risks[].id or contract.abort_conditions[].id
    description     TEXT        NOT NULL,
    severity        TEXT        NOT NULL DEFAULT 'high',  -- high | medium | low
    -- What the OS did in response
    action_taken    TEXT        NOT NULL DEFAULT 'paused', -- 'paused' | 'aborted' | 'alerted' | 'escalated'
    context         JSONB       NOT NULL DEFAULT '{}',
    resolved        BOOLEAN     NOT NULL DEFAULT FALSE,
    resolved_by     TEXT,
    resolved_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_contract_violations_workflow
    ON company_workflow_contract_violations (workflow_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_contract_violations_unresolved
    ON company_workflow_contract_violations (company_id, resolved, created_at DESC)
    WHERE resolved = FALSE;
