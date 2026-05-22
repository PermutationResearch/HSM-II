-- =============================================================================
-- Context Engineering Layer
-- Workflow state machine, context policies, and HITL scheduling
-- =============================================================================

-- ---------------------------------------------------------------------------
-- Workflow state machine
-- Tracks "where in the agentic process" a multi-step, multi-day workflow is.
-- This is the answer to: the OS needs a durable, queryable model of process
-- state — not a log, not a chat history, but a typed state machine.
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS company_workflow_states (
    id                   UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_key         TEXT        NOT NULL,
    title                TEXT        NOT NULL,
    -- Lifecycle phases
    -- created → planning → executing → awaiting_human → reviewing → complete
    --                    → failed  (from any phase)
    phase                TEXT        NOT NULL DEFAULT 'created',
    -- What kind of step is currently active
    -- agent_task | human_decision | tool_approval | context_review | parallel_fanout
    step_kind            TEXT,
    step_data            JSONB       NOT NULL DEFAULT '{}',
    -- Who holds this workflow right now (agent_id, user_ref, or null = unassigned)
    held_by              TEXT,
    -- Human-readable description of what the workflow is waiting for
    awaiting             TEXT,
    -- Which phase transitions are valid from current phase
    allowed_transitions  TEXT[]      NOT NULL DEFAULT '{}',
    -- Hierarchy — workflows can spawn child workflows
    parent_workflow_id   UUID        REFERENCES company_workflow_states(id),
    -- Optional pointer to a context_repo snapshot at time of last transition
    context_snapshot_id  UUID,
    meta                 JSONB       NOT NULL DEFAULT '{}',
    completed_at         TIMESTAMPTZ,
    failed_reason        TEXT,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (company_id, workflow_key)
);

CREATE INDEX IF NOT EXISTS idx_workflow_states_phase
    ON company_workflow_states (company_id, phase, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_workflow_states_held_by
    ON company_workflow_states (company_id, held_by) WHERE held_by IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_workflow_states_parent
    ON company_workflow_states (parent_workflow_id) WHERE parent_workflow_id IS NOT NULL;

-- Immutable transition log — the full history of how a workflow moved
CREATE TABLE IF NOT EXISTS company_workflow_transitions (
    id              UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    workflow_id     UUID        NOT NULL REFERENCES company_workflow_states(id) ON DELETE CASCADE,
    from_phase      TEXT        NOT NULL,
    to_phase        TEXT        NOT NULL,
    triggered_by    TEXT,                   -- user_ref or agent_id
    -- manual | automatic | hitl_resume | timeout | parent_signal
    trigger_kind    TEXT        NOT NULL DEFAULT 'manual',
    notes           TEXT,
    step_data       JSONB       NOT NULL DEFAULT '{}',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_workflow_transitions_workflow
    ON company_workflow_transitions (workflow_id, created_at DESC);

-- ---------------------------------------------------------------------------
-- Context policies
-- Role + phase → budget rules. The OS's answer to: "what should this person
-- see right now, given where we are in the process?"
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS context_policies (
    id               UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    policy_name      TEXT        NOT NULL,
    -- '*' matches any role / phase (wildcard fallback)
    role             TEXT        NOT NULL DEFAULT '*',
    workflow_phase   TEXT        NOT NULL DEFAULT '*',
    -- Tags control scoring in the combinator pipeline
    -- foreground_tags: always score maximum (these sections must appear)
    foreground_tags  TEXT[]      NOT NULL DEFAULT '{}',
    -- background_tags: score reduced by 50% (context but not primary)
    background_tags  TEXT[]      NOT NULL DEFAULT '{}',
    -- discard_tags: score = 0 (never included in this role/phase)
    discard_tags     TEXT[]      NOT NULL DEFAULT '{}',
    -- Combinator parameters (override the global defaults when this policy matches)
    keep_top_k       INT         NOT NULL DEFAULT 6,
    chunk_chars      INT         NOT NULL DEFAULT 3200,
    max_tokens       INT,                  -- NULL = unlimited
    -- Higher priority wins when multiple policies match
    priority         INT         NOT NULL DEFAULT 0,
    active           BOOLEAN     NOT NULL DEFAULT TRUE,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (company_id, policy_name)
);

CREATE INDEX IF NOT EXISTS idx_context_policies_lookup
    ON context_policies (company_id, role, workflow_phase, priority DESC)
    WHERE active = TRUE;

-- ---------------------------------------------------------------------------
-- HITL preferences
-- Per-user, per-action-kind learned preferences for when to interrupt.
-- The OS uses these to decide: pause and ask, or proceed autonomously?
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS hitl_preferences (
    id                      UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    user_ref                TEXT        NOT NULL,
    -- Action kinds the OS can take:
    -- tool_execution | memory_write | agent_spawn | external_api_call
    -- data_delete    | budget_commit | role_change | workflow_transition
    action_kind             TEXT        NOT NULL,
    -- Interrupt mode:
    -- auto        = always proceed without asking
    -- ask         = ask when risk score >= threshold
    -- always_ask  = always pause and surface to human
    mode                    TEXT        NOT NULL DEFAULT 'ask',
    -- Risk threshold for 'ask' mode (0.0–1.0); actions scoring above this pause
    risk_threshold          FLOAT       NOT NULL DEFAULT 0.5,
    -- Learning state: how many consecutive same-direction overrides have occurred
    override_count          INT         NOT NULL DEFAULT 0,
    -- 'toward_ask' | 'toward_auto' — direction of most recent override streak
    last_override_direction TEXT,
    -- Confidence in this preference (0.0–1.0); rises with consistent overrides
    confidence              FLOAT       NOT NULL DEFAULT 0.5,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (company_id, user_ref, action_kind)
);

CREATE INDEX IF NOT EXISTS idx_hitl_preferences_user
    ON hitl_preferences (company_id, user_ref);

-- Override events — the learning feed.
-- Each row records a case where the OS made a decision the human corrected.
-- After 3 consecutive same-direction overrides → preference is auto-updated.
CREATE TABLE IF NOT EXISTS hitl_override_events (
    id             UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    user_ref       TEXT        NOT NULL,
    action_kind    TEXT        NOT NULL,
    -- What the OS decided without asking
    os_decision    TEXT        NOT NULL,   -- 'proceed' | 'pause'
    -- What the human did when they saw it
    human_override TEXT        NOT NULL,   -- 'confirmed' | 'blocked' | 'modified'
    -- Which direction does this push the preference?
    direction      TEXT        NOT NULL,   -- 'toward_ask' | 'toward_auto'
    context        JSONB       NOT NULL DEFAULT '{}',
    workflow_id    UUID        REFERENCES company_workflow_states(id),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_hitl_overrides_learning
    ON hitl_override_events (company_id, user_ref, action_kind, created_at DESC);
