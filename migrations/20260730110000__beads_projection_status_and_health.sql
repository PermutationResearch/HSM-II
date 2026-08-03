-- Exact Beads source status and durable reconciliation health for selector
-- projections. Execution state remains a Company OS concern; canonical_status
-- preserves the external ledger state without pretending the two state
-- machines are identical.

ALTER TABLE company_flywheel_bead_evidence
    ADD COLUMN canonical_status TEXT NOT NULL DEFAULT 'unknown';

ALTER TABLE company_flywheel_bead_evidence
    ADD CONSTRAINT company_flywheel_bead_evidence_canonical_status_chk
    CHECK (
        canonical_status IN (
            'open', 'in_progress', 'blocked', 'deferred', 'closed',
            'tombstone', 'unknown'
        )
    );

CREATE TABLE company_beads_projection_reconciliation_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    reconciliation_id UUID NOT NULL,
    event_type TEXT NOT NULL CHECK (event_type IN ('started', 'succeeded', 'failed')),
    source_revision TEXT,
    summary JSONB NOT NULL DEFAULT '{}'::jsonb,
    error_class TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_beads_projection_reconciliation_revision_chk
        CHECK (
            source_revision IS NULL
            OR (btrim(source_revision) <> '' AND char_length(source_revision) <= 512)
        ),
    CONSTRAINT company_beads_projection_reconciliation_summary_chk
        CHECK (jsonb_typeof(summary) = 'object' AND pg_column_size(summary) <= 32768),
    CONSTRAINT company_beads_projection_reconciliation_error_chk
        CHECK (
            (event_type = 'failed' AND error_class IS NOT NULL
                AND btrim(error_class) <> '' AND char_length(error_class) <= 128)
            OR (event_type <> 'failed' AND error_class IS NULL)
        ),
    UNIQUE (company_id, reconciliation_id, event_type)
);

CREATE INDEX company_beads_projection_reconciliation_latest_idx
    ON company_beads_projection_reconciliation_events(company_id, created_at DESC, id DESC);

CREATE OR REPLACE FUNCTION company_beads_projection_reconciliation_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'Beads projection reconciliation events are append-only'
        USING ERRCODE = '55000';
END
$$;

CREATE TRIGGER company_beads_projection_reconciliation_events_append_only
    BEFORE UPDATE OR DELETE ON company_beads_projection_reconciliation_events
    FOR EACH ROW EXECUTE FUNCTION company_beads_projection_reconciliation_events_forbid_mutation();

ALTER TABLE company_beads_projection_reconciliation_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_beads_projection_reconciliation_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON company_beads_projection_reconciliation_events FROM PUBLIC;
GRANT SELECT ON company_beads_projection_reconciliation_events TO hsm_company_readonly;
GRANT SELECT, INSERT ON company_beads_projection_reconciliation_events TO hsm_company_runtime;
GRANT SELECT ON company_beads_projection_reconciliation_events TO hsm_company_reconciler;
GRANT ALL ON company_beads_projection_reconciliation_events TO hsm_admin;

COMMENT ON TABLE company_beads_projection_reconciliation_events IS
    'Append-only startup/periodic Beads projection reconciliation health; stalled started rows and explicit failures remain visible.';
