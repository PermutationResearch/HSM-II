-- Company-scoped per-agent file ownership leases (bead hsm-agent-file-leases-vnz).
--
-- Leases are authoritative Company OS records, not advisory hooks. Conflict
-- enforcement is transactional: writers serialize on a per-(company, path)
-- advisory lock, then check-and-insert, so no unique-index trickery is needed
-- for the shared/exclusive matrix. Path conflict identity is case-insensitive
-- (lower(path)) — explicit choice for Git checkouts on case-insensitive
-- filesystems (macOS/Windows); paths are stored as validated.
--
-- Every acquire/renew/release/expire/conflict appends a receipt row in
-- company_os_agent_file_lease_events. Receipts are append-only.

CREATE TABLE IF NOT EXISTS company_os_agent_file_lease_paths (
    company_id UUID NOT NULL,
    path_key TEXT NOT NULL,          -- lower(normalized path): conflict identity
    generation BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (company_id, path_key)
);

CREATE TABLE IF NOT EXISTS company_os_agent_file_leases (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID,
    run_id UUID,
    agent_id TEXT NOT NULL CHECK (length(agent_id) BETWEEN 1 AND 256),
    path TEXT NOT NULL CHECK (length(path) BETWEEN 1 AND 4096),
    path_key TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('exclusive', 'shared', 'advisory')),
    -- Successor-safe fence token: operations must present the CURRENT fence.
    fence TEXT NOT NULL UNIQUE,
    -- Per-(company, path) generation captured at acquisition; a successor
    -- exclusive lease bumps the counter, so stale holders drift.
    generation BIGINT NOT NULL,
    acquired_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    renewed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    released_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_agent_file_leases_active
    ON company_os_agent_file_leases (company_id, path_key)
    WHERE released_at IS NULL;

CREATE TABLE IF NOT EXISTS company_os_agent_file_lease_events (
    id BIGSERIAL PRIMARY KEY,
    company_id UUID NOT NULL,
    lease_id UUID,
    path TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    -- acquire | renew | release | expire | conflict | edit_publish | edit_refused
    event TEXT NOT NULL,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_agent_file_lease_events_company
    ON company_os_agent_file_lease_events (company_id, created_at);
