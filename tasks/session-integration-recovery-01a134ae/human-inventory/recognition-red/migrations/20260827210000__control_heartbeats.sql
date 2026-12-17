-- Control liveness heartbeats (hsm-control-liveness-0qzh).
--
-- Every governance-control failure to date shared one signature: the control
-- looked configured but nobody observed it firing. This table stamps when a
-- registered control last FIRED — not when it was configured. The registration
-- list is code-derived (src/company_os/control_liveness.rs), never a
-- hand-maintained fixture.
--
-- Deliberately a current-state projection, NOT an append-only ledger: a
-- heartbeat row is a monotone summary (last observed firing + running count)
-- whose per-firing evidence already lives in task_events / governance_events.
-- Appending one row per enforcement firing would grow without bound.
--
-- Deliberately NOT row-level-secured yet: the global /api/company/health
-- endpoint aggregates liveness across companies with no tenant context, and a
-- policy here would silently blank that read — recreating the exact
-- silent-dead-control failure this table exists to expose. Rows carry only
-- control ids, counts, and timestamps. Revisit under hsm-rls-cohort-expansion-1mye
-- once the health read has a deliberate cross-tenant carve-out.

CREATE TABLE IF NOT EXISTS control_heartbeats (
    company_id    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    control_id    TEXT NOT NULL CHECK (control_id ~ '^[a-z0-9_.:-]{1,64}$'),
    last_fired_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    fire_count    BIGINT NOT NULL DEFAULT 1 CHECK (fire_count > 0),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, control_id)
);

CREATE INDEX IF NOT EXISTS control_heartbeats_control_last_fired_idx
    ON control_heartbeats (control_id, last_fired_at DESC);

REVOKE ALL ON control_heartbeats FROM PUBLIC;
GRANT SELECT ON control_heartbeats TO hsm_company_readonly;
GRANT SELECT, INSERT, UPDATE ON control_heartbeats TO hsm_company_runtime;
GRANT SELECT ON control_heartbeats TO hsm_company_reconciler;
GRANT ALL ON control_heartbeats TO hsm_admin;

COMMENT ON TABLE control_heartbeats IS
    'When each registered governance control last observably fired (hsm-control-liveness-0qzh); current-state by design, evidence trail lives in the event ledgers.';
