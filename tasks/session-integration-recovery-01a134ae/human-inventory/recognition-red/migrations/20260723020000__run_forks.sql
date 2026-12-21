-- Run fork ledger (bead hsm-run-fork-branching-exw, first slice).
--
-- Forks a run at a decision point into competing branches the Gate/council
-- machinery later judges. This ledger owns the durable lineage and the
-- selection invariants; branch EXECUTION (worktree provisioning, run
-- spawning, evidence packs) composes above it.
--
-- Invariants enforced here:
--   * a branch belongs to exactly one fork and carries its own isolated
--     workspace slug and budget scope; two branches of one fork can never
--     share a workspace (uniqueness), which is the write-isolation ground;
--   * selection happens at most once per fork (winner_branch_id set-once);
--   * a losing branch is ARCHIVED, never deleted — rows are append-only
--     history and the losing branches stay queryable for audit.

CREATE TABLE company_os_run_forks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    parent_run_id UUID NOT NULL REFERENCES agent_runs(id) ON DELETE CASCADE,
    -- The decision point: the parent-run event sequence both branches share
    -- history up to. Interpretation belongs to the runtime; the ledger only
    -- requires it be explicit and non-negative.
    fork_point_sequence BIGINT NOT NULL CHECK (fork_point_sequence >= 0),
    created_by TEXT NOT NULL CHECK (length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Set exactly once by gate selection.
    winner_branch_id UUID,
    selection_rationale TEXT,
    selected_at TIMESTAMPTZ,
    CONSTRAINT ck_run_forks_selection_complete CHECK (
        (winner_branch_id IS NULL AND selection_rationale IS NULL AND selected_at IS NULL)
        OR (winner_branch_id IS NOT NULL AND selection_rationale IS NOT NULL
            AND selected_at IS NOT NULL)
    )
);

CREATE INDEX idx_run_forks_parent ON company_os_run_forks (company_id, parent_run_id);

CREATE TABLE company_os_run_fork_branches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    fork_id UUID NOT NULL REFERENCES company_os_run_forks(id) ON DELETE CASCADE,
    label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 128),
    -- The branch's isolated workspace. Uniqueness per fork is the
    -- write-isolation ground: no two branches may share one.
    workspace_slug TEXT NOT NULL CHECK (length(workspace_slug) BETWEEN 1 AND 256),
    -- Spend attribution scope for this branch's budget.
    budget_scope TEXT NOT NULL CHECK (length(budget_scope) BETWEEN 1 AND 256),
    -- The child run executing this branch, once spawned by the runtime.
    branch_run_id UUID REFERENCES agent_runs(id) ON DELETE SET NULL,
    state TEXT NOT NULL DEFAULT 'executing'
        CHECK (state IN ('executing', 'won', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    settled_at TIMESTAMPTZ,
    CONSTRAINT uq_run_fork_branch_label UNIQUE (fork_id, label),
    CONSTRAINT uq_run_fork_branch_workspace UNIQUE (fork_id, workspace_slug),
    CONSTRAINT uq_run_fork_branch_budget UNIQUE (fork_id, budget_scope)
);

CREATE INDEX idx_run_fork_branches_fork ON company_os_run_fork_branches (company_id, fork_id);

-- The winner must be one of the fork's own branches.
ALTER TABLE company_os_run_forks
    ADD CONSTRAINT fk_run_forks_winner
    FOREIGN KEY (winner_branch_id) REFERENCES company_os_run_fork_branches(id);
