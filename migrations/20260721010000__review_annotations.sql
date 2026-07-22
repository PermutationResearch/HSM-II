-- Governed diff-review annotations (bead hsm-fle, Task 21B persistence arc).
--
-- An annotation is INERT review data: a comment bound to (a) the exact
-- Company OS provenance the reviewed patch was produced under and (b) a
-- collision-safe Hashline anchor pair backed by the full-file snapshot digest.
-- It grants no mutation, task, verification, or promotion authority — that is
-- a bead requirement, and it is why this table carries no state machine, no
-- approval column, and no foreign key that could be read as an approval.
--
-- Scope is bounded on every row (company/task/run/attempt/agent/bead). Reads
-- are tenant-filtered; nothing here is global.
--
-- Idempotency: re-posting the identical annotation (same scope, same file
-- digest, same anchored range, same body) must not duplicate. That is what
-- the unique index below enforces, so a retried delivery collapses instead of
-- fanning out — the same discipline agent_channel uses for its sends.
--
-- Every persisted annotation appends an authored receipt into the canonical
-- governance_events store, consistent with the lease and hashline surfaces.

CREATE TABLE IF NOT EXISTS company_os_review_annotations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    -- Bounded scope.
    company_id UUID NOT NULL,
    task_id UUID,
    run_id UUID,
    attempt_id UUID,
    agent_id TEXT NOT NULL CHECK (length(agent_id) BETWEEN 1 AND 256),
    bead_id TEXT CHECK (bead_id IS NULL OR length(bead_id) BETWEEN 1 AND 128),

    -- Broker-produced provenance the displayed patch was bound to.
    workspace_generation BIGINT NOT NULL,
    backend TEXT NOT NULL CHECK (length(backend) BETWEEN 1 AND 32),
    vcs_commit_id TEXT NOT NULL CHECK (length(vcs_commit_id) BETWEEN 1 AND 128),
    vcs_change_id TEXT CHECK (vcs_change_id IS NULL OR length(vcs_change_id) BETWEEN 1 AND 128),

    -- Reviewed file + the full-file digest the anchors are backed by.
    path TEXT NOT NULL CHECK (length(path) BETWEEN 1 AND 4096),
    file_digest TEXT NOT NULL CHECK (length(file_digest) BETWEEN 1 AND 128),

    -- Collision-safe Hashline anchor pair (1-based line + content anchor).
    start_line INTEGER NOT NULL CHECK (start_line >= 1),
    start_anchor TEXT NOT NULL CHECK (length(start_anchor) BETWEEN 1 AND 128),
    end_line INTEGER NOT NULL CHECK (end_line >= 1),
    end_anchor TEXT NOT NULL CHECK (length(end_anchor) BETWEEN 1 AND 128),
    CHECK (end_line >= start_line),

    -- Bounded body. The 8 KiB ceiling matches AnnotationBounds::default().
    body TEXT NOT NULL CHECK (length(body) BETWEEN 1 AND 8192),

    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Idempotent re-post: identical annotation in the same scope collapses.
-- COALESCE keeps the optional scope columns comparable under UNIQUE.
CREATE UNIQUE INDEX IF NOT EXISTS uq_review_annotations_identity
    ON company_os_review_annotations (
        company_id,
        COALESCE(task_id, '00000000-0000-0000-0000-000000000000'::uuid),
        COALESCE(run_id, '00000000-0000-0000-0000-000000000000'::uuid),
        COALESCE(attempt_id, '00000000-0000-0000-0000-000000000000'::uuid),
        agent_id,
        path,
        file_digest,
        start_line,
        end_line,
        md5(body)
    );

-- Primary read path: a reviewer opening one file at one revision.
CREATE INDEX IF NOT EXISTS idx_review_annotations_file
    ON company_os_review_annotations (company_id, path, file_digest);

-- Secondary: everything a task/bead accumulated.
CREATE INDEX IF NOT EXISTS idx_review_annotations_task
    ON company_os_review_annotations (company_id, task_id);
