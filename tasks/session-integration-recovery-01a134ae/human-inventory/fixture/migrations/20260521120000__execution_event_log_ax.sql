-- google/ax-style execution substrate: monotonic seq per task, fork lineage, remote backends.

-- Monotonic sequence on task_events (AX-style client catch-up via after_seq).
ALTER TABLE task_events
    ADD COLUMN IF NOT EXISTS seq BIGINT;

-- Backfill existing rows per task ordered by created_at.
WITH numbered AS (
    SELECT id,
           ROW_NUMBER() OVER (PARTITION BY task_id ORDER BY created_at ASC, id ASC) AS rn
    FROM task_events
    WHERE seq IS NULL
)
UPDATE task_events te
SET seq = numbered.rn
FROM numbered
WHERE te.id = numbered.id;

ALTER TABLE task_events
    ALTER COLUMN seq SET NOT NULL;

-- Default for new rows: next seq per task (set in application layer; fallback trigger optional).
CREATE UNIQUE INDEX IF NOT EXISTS uq_task_events_task_seq
    ON task_events (task_id, seq);

CREATE INDEX IF NOT EXISTS idx_task_events_task_seq
    ON task_events (task_id, seq ASC);

-- Fork lineage (ax fork --src-conversation --src-seq).
ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS forked_from_task_id UUID REFERENCES tasks(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS forked_from_seq BIGINT;

CREATE INDEX IF NOT EXISTS idx_tasks_forked_from
    ON tasks (forked_from_task_id) WHERE forked_from_task_id IS NOT NULL;

-- Optional remote execution endpoint on runtime daemons (AgentService-style address).
ALTER TABLE runtime_daemons
    ADD COLUMN IF NOT EXISTS execution_backend TEXT,
    ADD COLUMN IF NOT EXISTS execution_endpoint TEXT;
