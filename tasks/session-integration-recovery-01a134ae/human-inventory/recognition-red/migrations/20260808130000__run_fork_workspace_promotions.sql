-- Durable, crash-recoverable promotion intent for a selected run-fork branch.
--
-- The VCS broker owns the filesystem apply. This table owns the higher-level
-- run-fork fact: exactly which selected winner, fork point, parent snapshot,
-- winner snapshot, and structural file-tree delta were authorized. Postgres
-- and the filesystem are deliberately not presented as one transaction:
-- `prepared` is committed before the broker apply, and `applied` is settled
-- after it. A retry reconciles either crash boundary.

CREATE TABLE company_os_run_fork_workspace_promotions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    fork_id UUID NOT NULL REFERENCES company_os_run_forks(id) ON DELETE CASCADE,
    -- `agent_runs` is a compatibility relation by this migration epoch, not a
    -- base table that can accept new foreign keys. The parent is validated and
    -- locked through `company_os_run_forks`; this immutable copy fingerprints
    -- that already-governed relationship in the promotion receipt.
    parent_run_id UUID NOT NULL,
    winner_branch_id UUID NOT NULL REFERENCES company_os_run_fork_branches(id) ON DELETE RESTRICT,
    fork_point_sequence BIGINT NOT NULL CHECK (fork_point_sequence >= 0),
    fork_point_fingerprint TEXT NOT NULL CHECK (fork_point_fingerprint ~ '^[0-9a-f]{64}$'),
    parent_workspace_slug TEXT NOT NULL CHECK (length(parent_workspace_slug) BETWEEN 1 AND 256),
    winner_workspace_slug TEXT NOT NULL CHECK (length(winner_workspace_slug) BETWEEN 1 AND 256),
    backend TEXT NOT NULL CHECK (backend IN ('git', 'jujutsu')),
    delta_domain TEXT NOT NULL DEFAULT 'broker-file-tree.v1'
        CHECK (delta_domain = 'broker-file-tree.v1'),
    parent_fingerprint TEXT NOT NULL CHECK (parent_fingerprint ~ '^[0-9a-f]{64}$'),
    winner_fingerprint TEXT NOT NULL CHECK (winner_fingerprint ~ '^[0-9a-f]{64}$'),
    delta_digest TEXT NOT NULL CHECK (delta_digest ~ '^[0-9a-f]{64}$'),
    state TEXT NOT NULL DEFAULT 'prepared' CHECK (state IN ('prepared', 'applied')),
    prepared_by TEXT NOT NULL CHECK (length(prepared_by) BETWEEN 1 AND 256),
    prepared_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    applied_at TIMESTAMPTZ,
    CONSTRAINT uq_run_fork_workspace_promotion UNIQUE (company_id, fork_id),
    CONSTRAINT ck_run_fork_workspace_promotion_state CHECK (
        (state = 'prepared' AND applied_at IS NULL)
        OR (state = 'applied' AND applied_at IS NOT NULL)
    )
);

CREATE INDEX idx_run_fork_workspace_promotions_winner
    ON company_os_run_fork_workspace_promotions (company_id, winner_branch_id);

-- Promotion identity is immutable; only the crash-recovery state may settle.
CREATE FUNCTION company_os_run_fork_workspace_promotion_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.fork_id, NEW.parent_run_id, NEW.winner_branch_id,
        NEW.fork_point_sequence, NEW.fork_point_fingerprint,
        NEW.parent_workspace_slug, NEW.winner_workspace_slug, NEW.backend,
        NEW.delta_domain, NEW.parent_fingerprint, NEW.winner_fingerprint,
        NEW.delta_digest, NEW.prepared_by, NEW.prepared_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.fork_id, OLD.parent_run_id, OLD.winner_branch_id,
        OLD.fork_point_sequence, OLD.fork_point_fingerprint,
        OLD.parent_workspace_slug, OLD.winner_workspace_slug, OLD.backend,
        OLD.delta_domain, OLD.parent_fingerprint, OLD.winner_fingerprint,
        OLD.delta_digest, OLD.prepared_by, OLD.prepared_at
    ) THEN
        RAISE EXCEPTION 'run-fork workspace promotion identity is immutable';
    END IF;
    IF NEW.state <> OLD.state AND NOT (OLD.state = 'prepared' AND NEW.state = 'applied') THEN
        RAISE EXCEPTION 'illegal run-fork workspace promotion transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_run_fork_workspace_promotion_enforce_update
BEFORE UPDATE ON company_os_run_fork_workspace_promotions
FOR EACH ROW EXECUTE FUNCTION company_os_run_fork_workspace_promotion_enforce_update();

-- One append-only terminal receipt for the one promotion row. The partial
-- unique index also protects against any future writer bypassing the Rust
-- row lock and retry discipline.
CREATE UNIQUE INDEX uq_run_fork_workspace_promotion_terminal_receipt
    ON governance_events_stored (company_id, subject_id, action)
    WHERE subject_type = 'run_fork_workspace_promotion'
      AND action = 'run_fork_workspace_promoted';
