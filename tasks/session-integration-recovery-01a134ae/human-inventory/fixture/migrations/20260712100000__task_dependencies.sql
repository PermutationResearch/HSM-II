-- Many-to-many dependency edges for the task graph (ATG frontier semantics).
-- `blocked_by_task_id` on tasks remains a legacy single-edge; materialized
-- plans write real DAG edges here. A task is frontier-ready only when every
-- dependency row's task is done/closed/cancelled.
CREATE TABLE IF NOT EXISTS task_dependencies (
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id          UUID NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_task_id UUID NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    created_by       TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, depends_on_task_id),
    CHECK (task_id <> depends_on_task_id)
);

CREATE INDEX IF NOT EXISTS idx_task_dependencies_company ON task_dependencies(company_id);
CREATE INDEX IF NOT EXISTS idx_task_dependencies_depends_on ON task_dependencies(depends_on_task_id);
