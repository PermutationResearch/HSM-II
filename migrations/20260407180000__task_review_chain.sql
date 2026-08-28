-- Review & approval chain on tasks
-- reviewer_persona: who must review before closing
-- approver_persona: who must give final approval
-- review_state: none | pending_review | reviewed | pending_approval | approved | rejected
-- parent_task_id: task this was spawned from (plan → build chain)

ALTER TABLE tasks
  ADD COLUMN IF NOT EXISTS reviewer_persona  TEXT,
  ADD COLUMN IF NOT EXISTS approver_persona  TEXT,
  ADD COLUMN IF NOT EXISTS review_state      TEXT NOT NULL DEFAULT 'none',
  ADD COLUMN IF NOT EXISTS parent_task_id    UUID REFERENCES tasks(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_review_state    ON tasks(company_id, review_state);
CREATE INDEX IF NOT EXISTS idx_tasks_parent          ON tasks(parent_task_id);
