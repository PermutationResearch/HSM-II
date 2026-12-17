-- Durable owned-region identity (bead hsm-3c8, gate item 2).
--
-- A candidate RegionRuntime's own persistence is NOT trusted. The Company OS
-- caller journals the (region_id, event_seq) pair here — the same
-- company/run-scoped, tenant-FK'd shape as the tool-cycle journal — so region
-- identity survives process loss under Company OS's own guarantees, not the
-- runtime crate's. Append-friendly upsert: event_seq only advances.

CREATE TABLE IF NOT EXISTS company_os_region_identity (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    region_id UUID NOT NULL,
    run_id UUID,
    label TEXT NOT NULL CHECK (char_length(btrim(label)) BETWEEN 1 AND 256),
    runtime TEXT NOT NULL CHECK (char_length(btrim(runtime)) BETWEEN 1 AND 64),
    event_seq BIGINT NOT NULL CHECK (event_seq >= 0),
    -- Terminal outcome once reached: completed | failed | cancelled | panicked.
    outcome TEXT CHECK (outcome IN ('completed', 'failed', 'cancelled', 'panicked')),
    opened_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, region_id)
);

CREATE INDEX IF NOT EXISTS idx_region_identity_run
    ON company_os_region_identity (company_id, run_id);
