-- Lease identity for safe native-worker crash recovery.
--
-- A `running` agent_runs row alone proves neither liveness nor ownership. The
-- recovery protocol therefore uses a renewable owner generation and expiry;
-- terminal settlement must later require the same generation so a reclaimed
-- worker cannot be completed by a late prior process.

ALTER TABLE agent_runs
    ADD COLUMN IF NOT EXISTS native_session_id TEXT,
    ADD COLUMN IF NOT EXISTS worker_lease_generation UUID,
    ADD COLUMN IF NOT EXISTS worker_lease_expires_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS worker_lease_heartbeat_at TIMESTAMPTZ;

ALTER TABLE agent_runs
    DROP CONSTRAINT IF EXISTS agent_runs_native_session_id_chk;

ALTER TABLE agent_runs
    ADD CONSTRAINT agent_runs_native_session_id_chk
    CHECK (native_session_id IS NULL OR char_length(btrim(native_session_id)) BETWEEN 1 AND 256);

ALTER TABLE agent_runs
    DROP CONSTRAINT IF EXISTS agent_runs_worker_lease_pair_chk;

ALTER TABLE agent_runs
    ADD CONSTRAINT agent_runs_worker_lease_pair_chk
    CHECK (
        (worker_lease_generation IS NULL
         AND worker_lease_expires_at IS NULL
         AND worker_lease_heartbeat_at IS NULL)
        OR
        (worker_lease_generation IS NOT NULL
         AND worker_lease_expires_at IS NOT NULL
         AND worker_lease_heartbeat_at IS NOT NULL)
    );

CREATE INDEX IF NOT EXISTS idx_agent_runs_native_worker_reclaim
    ON agent_runs (company_id, task_id, worker_lease_expires_at)
    WHERE status = 'running' AND worker_lease_generation IS NOT NULL;
