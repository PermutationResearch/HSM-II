-- Sentinel hierarchical security memory.
--
-- Three levels of persistent security intelligence for the HSM-II ↔ Sentinel integration:
--   Level 1 — per-session (lives in Sentinel's in-process behavioral anomaly engine)
--   Level 2 — per-tenant  (sentinel_pattern_memory, sentinel_tenant_baseline, sentinel_policy_audit)
--   Level 3 — cross-tenant (sentinel_global_signatures)
--
-- Sentinel (TypeScript) writes events via POST /sentinel/events and /sentinel/baseline.
-- HSM-II serves recommendations via GET /sentinel/recommendations.

-- ── Level 2: per-tenant attack pattern memory ─────────────────────────────────

CREATE TABLE IF NOT EXISTS sentinel_pattern_memory (
    id               UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    pattern_type     TEXT         NOT NULL,   -- 'autonomous-refinement-loop', 'velocity-attack', 'near-duplicate-storm', ...
    fingerprint      TEXT         NOT NULL,   -- structural signature (not content); used for dedup and cross-tenant matching
    first_seen_at    TIMESTAMPTZ  NOT NULL DEFAULT now(),
    last_seen_at     TIMESTAMPTZ  NOT NULL DEFAULT now(),
    occurrence_count INT          NOT NULL DEFAULT 1,
    resolved         BOOL         NOT NULL DEFAULT FALSE,
    resolved_by      JSONB,                   -- [{field, from, to}] — the policy delta that stopped this pattern
    recurrence_count INT          NOT NULL DEFAULT 0,
    do_not_revert    BOOL         NOT NULL DEFAULT FALSE,
    confidence       FLOAT        NOT NULL DEFAULT 1.0,
    raw_payload      JSONB        NOT NULL DEFAULT '{}'::jsonb,
    UNIQUE (company_id, fingerprint)
);

COMMENT ON TABLE sentinel_pattern_memory IS
    'Per-tenant attack pattern memory. Tracks known attack signatures, their resolutions, and regression-prevention (do_not_revert) flags. Written by HSM-II on receipt of pattern_resolved events from Sentinel.';

CREATE INDEX IF NOT EXISTS idx_sentinel_pattern_company
    ON sentinel_pattern_memory (company_id, resolved, last_seen_at DESC);

CREATE INDEX IF NOT EXISTS idx_sentinel_pattern_type
    ON sentinel_pattern_memory (company_id, pattern_type, resolved);

CREATE INDEX IF NOT EXISTS idx_sentinel_pattern_recurrence
    ON sentinel_pattern_memory (company_id, recurrence_count DESC)
    WHERE recurrence_count > 0;

-- ── Level 2: policy diff / audit log ─────────────────────────────────────────

CREATE TABLE IF NOT EXISTS sentinel_policy_audit (
    id             UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    changed_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    changed_by     TEXT        NOT NULL,  -- 'operator' | 'bandit' | 'hsm-recommendation' | 'auto-managed'
    policy_before  JSONB       NOT NULL DEFAULT '{}'::jsonb,
    policy_after   JSONB       NOT NULL DEFAULT '{}'::jsonb,
    diff           JSONB       NOT NULL DEFAULT '[]'::jsonb,  -- [{field, from, to}]
    rationale      TEXT,
    pattern_ids    UUID[]      NOT NULL DEFAULT '{}',         -- pattern_memory rows that motivated this change
    outcome        JSONB,       -- backfilled ~24h later: {flagged_before, flagged_after, fp_rate_delta}
    outcome_at     TIMESTAMPTZ,
    do_not_revert  BOOL        NOT NULL DEFAULT FALSE
);

COMMENT ON TABLE sentinel_policy_audit IS
    'Append-only log of every Sentinel policy mutation. Feeds the do_not_revert regression gate and surfaces rationale in recommendation narratives. Never updated in-place — outcomes are backfilled via a separate UPDATE on outcome_at.';

CREATE INDEX IF NOT EXISTS idx_sentinel_policy_audit_company
    ON sentinel_policy_audit (company_id, changed_at DESC);

CREATE INDEX IF NOT EXISTS idx_sentinel_policy_audit_dnr
    ON sentinel_policy_audit (company_id, do_not_revert)
    WHERE do_not_revert = TRUE;

-- ── Level 2: tenant traffic baseline ─────────────────────────────────────────

CREATE TABLE IF NOT EXISTS sentinel_tenant_baseline (
    company_id            UUID        PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    p50_req_per_min       FLOAT,
    p95_req_per_min       FLOAT,
    domain_fingerprint    JSONB       NOT NULL DEFAULT '{}'::jsonb,  -- topic cluster distribution
    trusted_agent_ids     TEXT[]      NOT NULL DEFAULT '{}',
    baseline_window_days  INT         NOT NULL DEFAULT 14,
    bandit_arm_variance   FLOAT,       -- latest UCB1 reward variance across surcharge arms
    bandit_oscillating    BOOL        NOT NULL DEFAULT FALSE,
    bandit_updated_at     TIMESTAMPTZ
);

COMMENT ON TABLE sentinel_tenant_baseline IS
    'One row per tenant. Rolling traffic baseline plus bandit convergence status, refreshed periodically by Sentinel via POST /sentinel/baseline. Used by the recommendation engine to detect threshold drift and bandit oscillation.';

-- ── Level 3: cross-tenant anonymized signatures ───────────────────────────────

CREATE TABLE IF NOT EXISTS sentinel_global_signatures (
    id            UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    pattern_type  TEXT        NOT NULL,
    fingerprint   TEXT        NOT NULL UNIQUE,
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    tenant_count  INT         NOT NULL DEFAULT 1,
    resolved_by   JSONB,   -- canonical resolution PolicyDelta if a majority of tenants converged on the same fix
    active        BOOL        NOT NULL DEFAULT TRUE
);

COMMENT ON TABLE sentinel_global_signatures IS
    'Cross-tenant anonymized attack signatures. Promoted from sentinel_pattern_memory when >=2 tenants share the same fingerprint. Used to pre-warm tenant policies before a known attack hits them.';

CREATE INDEX IF NOT EXISTS idx_sentinel_global_active
    ON sentinel_global_signatures (active, last_seen_at DESC);

CREATE INDEX IF NOT EXISTS idx_sentinel_global_fingerprint
    ON sentinel_global_signatures (fingerprint);
