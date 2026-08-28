-- Add task_kind to distinguish planning tasks from execution tasks.
-- 'task'  — normal execution issue (default, backwards-compatible)
-- 'plan'  — a planning artifact; once approved (state = 'done'), the UI
--           offers a "Build" button that creates a new execution task from
--           this plan's specification.

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS task_kind TEXT NOT NULL DEFAULT 'task';

CREATE INDEX IF NOT EXISTS idx_tasks_kind ON tasks(company_id, task_kind);
