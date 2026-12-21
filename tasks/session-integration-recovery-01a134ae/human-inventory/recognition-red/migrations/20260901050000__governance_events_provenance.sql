-- Request provenance on the governance ledger.
--
-- The task/goal/project event ledgers carry causation_id, correlation_id and
-- idempotency_key (migration 20260809130000) and copy them from the
-- transaction-local hsm.event_* settings that admission installs. The
-- governance ledger, which every mutation also writes, did not, so the
-- "why did this happen" view could join a task-state change to its request
-- but not the governance receipt written in the same transaction.
--
-- `governance_events` is a retention view over `governance_events_stored`
-- (migration 20260801090000). The base table takes the columns; the view is
-- re-created with the same predicate so the columns are visible and writable
-- through it. No uniqueness on idempotency_key here: one admitted request
-- legitimately writes several governance receipts.

ALTER TABLE governance_events_stored
    ADD COLUMN IF NOT EXISTS causation_id UUID,
    ADD COLUMN IF NOT EXISTS correlation_id UUID,
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;

ALTER TABLE governance_events_stored
    ADD CONSTRAINT governance_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL
        OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    );

CREATE INDEX governance_events_correlation_idx
    ON governance_events_stored (company_id, correlation_id)
    WHERE correlation_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.governance_events_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT;
    raw_correlation TEXT;
    raw_idempotency TEXT;
BEGIN
    -- Explicit envelope values win; the transaction-local settings are the
    -- bridge for the 200+ existing writers that do not pass them.
    raw_causation := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN
        NEW.causation_id := raw_causation::UUID;
    END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN
        NEW.correlation_id := raw_correlation::UUID;
    END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN
        NEW.idempotency_key := raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN
        NEW.idempotency_key := btrim(NEW.idempotency_key);
    END IF;
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.governance_events_provenance_before_insert() FROM PUBLIC;
CREATE TRIGGER governance_events_provenance_before_insert
    BEFORE INSERT ON governance_events_stored
    FOR EACH ROW EXECUTE FUNCTION public.governance_events_provenance_before_insert();

-- Same predicate as 20260801090000; only the column list grows.
CREATE OR REPLACE VIEW governance_events AS
    SELECT g.*
      FROM governance_events_stored g
     WHERE COALESCE(
             g.created_at > public.company_retention_cutoff(g.company_id, 'governance_events'),
             TRUE);

DO $governance_events_view_exposes_provenance$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'governance_events'
          AND column_name = 'correlation_id'
    ) THEN
        RAISE EXCEPTION 'governance_events view does not expose provenance columns';
    END IF;
END
$governance_events_view_exposes_provenance$;
