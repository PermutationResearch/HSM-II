-- Close the workflow-frame event envelope gap.
--
-- The frame projection already appends complete snapshots, but its event table
-- was the one newer lane without a provenance/schema trigger.  Keep the
-- projection disposable while making every direct canonical append carry the
-- same causal envelope and aggregate identity checks as the other ledgers.

ALTER TABLE public.company_workflow_frame_events
    ADD CONSTRAINT company_workflow_frame_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, frame_id, 'id'
        )
    );

CREATE OR REPLACE FUNCTION public.company_workflow_frame_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
BEGIN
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

    IF NOT EXISTS (
        SELECT 1
          FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = 'workflow_frame'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION
            'unsupported immutable workflow-frame event schema: %, %, %',
            NEW.event_type, NEW.schema_version, NEW.frame_id
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_workflow_frame_events_provenance_before_insert
    ON public.company_workflow_frame_events;
CREATE TRIGGER company_workflow_frame_events_provenance_before_insert
    BEFORE INSERT ON public.company_workflow_frame_events
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_event_provenance_before_insert();

REVOKE ALL ON FUNCTION public.company_workflow_frame_event_provenance_before_insert() FROM PUBLIC;

COMMENT ON FUNCTION public.company_workflow_frame_event_provenance_before_insert() IS
    'Validates workflow-frame event schemas and fills transaction-local causation, correlation, and idempotency metadata before an immutable append.';
