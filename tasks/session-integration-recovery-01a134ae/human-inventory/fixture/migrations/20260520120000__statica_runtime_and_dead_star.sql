-- Statica parity: runtime daemon registry + Dead Star contributor preservation ledger.
--
-- Maps the two Statica features that were not yet representable in Company OS:
--   1. Runtime Dashboard — visibility into local agent daemons and their detected CLIs.
--   2. Dead Star Protocol — preserved judgment of departed contributors as reviewers,
--      with a local royalty ledger (Solana/Base settlement is left as an external concern;
--      this table is the source of truth for who's owed what).

-- ── Runtime daemon registry ──────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS runtime_daemons (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    device_id           TEXT NOT NULL,
    agent_ref           TEXT NOT NULL,
    host                TEXT,
    platform            TEXT,
    detected_clis       JSONB NOT NULL DEFAULT '[]',
    poll_interval_secs  INT NOT NULL DEFAULT 5,
    status              TEXT NOT NULL DEFAULT 'online',
    daemon_version      TEXT,
    metadata            JSONB NOT NULL DEFAULT '{}',
    registered_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_heartbeat_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (status IN ('online', 'idle', 'offline', 'error')),
    UNIQUE (company_id, device_id, agent_ref)
);

CREATE INDEX IF NOT EXISTS idx_runtime_daemons_company_status
    ON runtime_daemons (company_id, status);
CREATE INDEX IF NOT EXISTS idx_runtime_daemons_last_heartbeat
    ON runtime_daemons (last_heartbeat_at);

-- ── Dead Star Protocol: preserved contributors ───────────────────────────────

CREATE TABLE IF NOT EXISTS dead_star_contributors (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    contributor_name    TEXT NOT NULL,
    role                TEXT,
    -- ISO date the contributor departed / was preserved
    departed_at         TIMESTAMPTZ,
    -- Free-form corpus of judgments — code review patterns, design preferences,
    -- "never do X", "always check Y" — used by the review endpoint to evaluate work.
    judgment_corpus     TEXT NOT NULL DEFAULT '',
    -- Beneficiary metadata. Free-form so settlement can happen via any channel
    -- (Solana, Base, payroll, foundation grant). Example:
    --   { "type": "solana", "address": "…", "split_bps": 10000 }
    beneficiary_meta    JSONB NOT NULL DEFAULT '{}',
    -- Default royalty rate (basis points; 100 = 1%) applied to tasks this contributor reviews.
    royalty_rate_bps    INT NOT NULL DEFAULT 0 CHECK (royalty_rate_bps >= 0 AND royalty_rate_bps <= 10000),
    status              TEXT NOT NULL DEFAULT 'active',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (status IN ('active', 'paused', 'retired')),
    UNIQUE (company_id, contributor_name)
);

CREATE INDEX IF NOT EXISTS idx_dead_star_contributors_company
    ON dead_star_contributors (company_id, status);

-- ── Dead Star Protocol: royalty ledger ───────────────────────────────────────

CREATE TABLE IF NOT EXISTS dead_star_royalty_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    contributor_id      UUID NOT NULL REFERENCES dead_star_contributors(id) ON DELETE CASCADE,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    -- 'review' = posted a verdict on a task; 'reference' = task referenced their corpus
    event_kind          TEXT NOT NULL,
    -- Verdict text and amount captured at the moment of accrual
    verdict             TEXT,
    amount_usd          NUMERIC(18, 6) NOT NULL DEFAULT 0,
    -- Status of the off-chain / on-chain settlement
    settlement_status   TEXT NOT NULL DEFAULT 'pending',
    settlement_meta     JSONB NOT NULL DEFAULT '{}',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    settled_at          TIMESTAMPTZ,
    CHECK (event_kind IN ('review', 'reference', 'manual')),
    CHECK (settlement_status IN ('pending', 'settled', 'cancelled'))
);

CREATE INDEX IF NOT EXISTS idx_dead_star_royalty_contributor
    ON dead_star_royalty_events (contributor_id, settlement_status);
CREATE INDEX IF NOT EXISTS idx_dead_star_royalty_company_created
    ON dead_star_royalty_events (company_id, created_at DESC);
