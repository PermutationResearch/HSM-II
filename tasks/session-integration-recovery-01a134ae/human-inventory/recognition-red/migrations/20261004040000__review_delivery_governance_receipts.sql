-- Move the connector's durable review-delivery receipt into the governed
-- ledger. Keep the former relation name as a read-only projection for existing
-- readers and database guards; there is no second writable receipt ledger.
-- The preceding family migration may still be uncommitted in a shared tree.
ALTER TABLE public.governance_events_stored
    ADD COLUMN IF NOT EXISTS family TEXT NOT NULL DEFAULT 'governance';
-- SELECT * in a view is expanded when the view is created. Recreate it so
-- runtime INSERTs through the public view can name the family column.
CREATE OR REPLACE VIEW public.governance_events AS
    SELECT g.* FROM public.governance_events_stored g
     WHERE COALESCE(
         g.created_at > public.company_retention_cutoff(g.company_id,'governance_events'),
         TRUE);

INSERT INTO public.governance_events_stored
    (id,company_id,actor,action,subject_type,subject_id,payload,origin,family,created_at)
SELECT r.id,r.company_id,'review_delivery_connector',
       'review_delivery_connector_receipt','review_delivery_batch',
       r.delivery_batch_id::text,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema','company-os.review-delivery-receipt/v1'),
       'system','review_delivery',r.created_at
  FROM public.company_review_delivery_receipts r
ON CONFLICT (id) DO NOTHING;

DO $verify_review_delivery_backfill$
BEGIN
    IF EXISTS (
        SELECT 1 FROM public.company_review_delivery_receipts r
        LEFT JOIN public.governance_events_stored e ON e.id=r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system'
           OR e.family IS DISTINCT FROM 'review_delivery'
           OR e.action IS DISTINCT FROM 'review_delivery_connector_receipt'
           OR e.subject_type IS DISTINCT FROM 'review_delivery_batch'
           OR e.subject_id IS DISTINCT FROM r.delivery_batch_id::text
           OR e.payload IS DISTINCT FROM
              ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema','company-os.review-delivery-receipt/v1'))
    ) THEN
        RAISE EXCEPTION 'review delivery receipt backfill is not lossless';
    END IF;
END
$verify_review_delivery_backfill$;

CREATE UNIQUE INDEX uq_review_delivery_governance_batch
    ON public.governance_events_stored(company_id,subject_id)
    WHERE action='review_delivery_connector_receipt' AND origin='system';
CREATE UNIQUE INDEX uq_review_delivery_governance_remote
    ON public.governance_events_stored(company_id,(payload->>'provider'),(payload->>'remote_id'))
    WHERE action='review_delivery_connector_receipt' AND origin='system';

CREATE OR REPLACE FUNCTION public.company_review_delivery_governance_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
DECLARE
    p JSONB := NEW.payload;
BEGIN
    IF NEW.action<>'review_delivery_connector_receipt'
       AND NEW.family<>'review_delivery' THEN
        RETURN NEW;
    END IF;
    IF NEW.action<>'review_delivery_connector_receipt'
       OR NEW.family<>'review_delivery' OR NEW.origin<>'system'
       OR NEW.actor<>'review_delivery_connector'
       OR NEW.subject_type<>'review_delivery_batch'
       OR jsonb_typeof(p)<>'object'
       OR p->>'schema'<>'company-os.review-delivery-receipt/v1'
       OR p->>'delivery_batch_id' IS DISTINCT FROM NEW.subject_id
       OR jsonb_typeof(p->'receipt')<>'object'
       OR jsonb_typeof(p->'acknowledged')<>'boolean'
       OR jsonb_typeof(p->'resolved')<>'boolean'
       OR p->'receipt'->>'provider' IS DISTINCT FROM p->>'provider'
       OR p->'receipt'->>'remote_id' IS DISTINCT FROM p->>'remote_id'
       OR p->'receipt'->'acknowledged' IS DISTINCT FROM p->'acknowledged'
       OR p->'receipt'->'resolved' IS DISTINCT FROM p->'resolved'
       OR length(p->>'provider') NOT BETWEEN 1 AND 128
       OR p->>'remote_id' IS NULL
       OR length(p->>'remote_id') NOT BETWEEN 1 AND 512
       OR p->>'connector_config_digest' !~ '^[0-9a-f]{64}$'
       OR octet_length((p->'receipt')::text)>16384 THEN
        RAISE EXCEPTION 'review delivery governance receipt payload is invalid';
    END IF;
    -- UUID and generation casts deliberately refuse malformed payloads.
    IF NOT public.company_review_delivery_batch_complete(
        NEW.company_id,NEW.subject_id::UUID)
       OR NOT EXISTS (
           SELECT 1 FROM public.company_review_delivery_attempts a
            WHERE a.company_id=NEW.company_id
              AND a.id=(p->>'delivery_attempt_id')::UUID
              AND a.delivery_batch_id=NEW.subject_id::UUID
              AND a.lease_generation=(p->>'delivery_attempt_generation')::BIGINT
              AND a.connector_id=(p->>'connector_id')::UUID
              AND a.account_id=(p->>'account_id')::UUID
              AND a.provider=p->>'provider'
              AND a.connector_config_digest=p->>'connector_config_digest'
              AND a.connector_idempotency_key=p->>'connector_idempotency_key'
              AND a.status='started' AND a.lease_expires_at>clock_timestamp()
       ) THEN
        RAISE EXCEPTION 'delivery receipt requires the live fenced attempt and complete findings';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER review_delivery_governance_guard
    BEFORE INSERT ON public.governance_events_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_governance_guard();

-- The old sync-claim FK carried the complete provider identity. Its replacement
-- checks the same immutable governance payload on both insert and update,
-- including fenced reclaim updates that the existing claim guard permits.
ALTER TABLE public.company_review_delivery_sync_claims
    DROP CONSTRAINT review_sync_claim_receipt_fk;
CREATE OR REPLACE FUNCTION public.company_review_sync_claim_receipt_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.governance_events_stored e
         WHERE e.company_id=NEW.company_id
           AND e.action='review_delivery_connector_receipt'
           AND e.origin='system' AND e.family='review_delivery'
           AND e.subject_id=NEW.delivery_batch_id::text
           AND e.payload->>'connector_id'=NEW.connector_id::text
           AND e.payload->>'account_id'=NEW.account_id::text
           AND e.payload->>'provider'=NEW.provider
           AND e.payload->>'connector_config_digest'=NEW.connector_config_digest
           AND e.payload->>'remote_id'=NEW.remote_id
    ) THEN
        RAISE EXCEPTION 'sync claim requires the exact durable delivery receipt';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER trg_review_sync_claim_receipt_guard
    BEFORE INSERT OR UPDATE ON public.company_review_delivery_sync_claims
    FOR EACH ROW EXECUTE FUNCTION public.company_review_sync_claim_receipt_guard();

DROP TABLE public.company_review_delivery_receipts;
CREATE VIEW public.company_review_delivery_receipts AS
SELECT e.id,e.company_id,
       (e.payload->>'delivery_batch_id')::UUID AS delivery_batch_id,
       (e.payload->>'delivery_attempt_id')::UUID AS delivery_attempt_id,
       (e.payload->>'delivery_attempt_generation')::BIGINT AS delivery_attempt_generation,
       e.payload->>'connector_idempotency_key' AS connector_idempotency_key,
       (e.payload->>'connector_id')::UUID AS connector_id,
       (e.payload->>'account_id')::UUID AS account_id,
       e.payload->>'connector_config_digest' AS connector_config_digest,
       e.payload->>'provider' AS provider,
       e.payload->>'remote_id' AS remote_id,
       (e.payload->>'acknowledged')::BOOLEAN AS acknowledged,
       (e.payload->>'resolved')::BOOLEAN AS resolved,
       e.payload->'receipt' AS receipt,e.created_at
  FROM public.governance_events_stored e
 WHERE e.action='review_delivery_connector_receipt'
   AND e.origin='system' AND e.family='review_delivery';
REVOKE ALL ON public.company_review_delivery_receipts FROM PUBLIC;
GRANT SELECT ON public.company_review_delivery_receipts
    TO hsm_company_runtime,hsm_company_readonly;

DO $verify_review_delivery_projection$
BEGIN
    IF EXISTS (
        SELECT 1 FROM public.governance_events_stored e
        LEFT JOIN public.company_review_delivery_receipts r ON r.id=e.id
        WHERE e.action='review_delivery_connector_receipt'
          AND e.origin='system' AND e.family='review_delivery'
          AND (r.id IS NULL OR r.company_id IS DISTINCT FROM e.company_id
               OR r.receipt IS DISTINCT FROM e.payload->'receipt')
    ) THEN
        RAISE EXCEPTION 'review delivery receipt projection is incomplete';
    END IF;
END
$verify_review_delivery_projection$;
