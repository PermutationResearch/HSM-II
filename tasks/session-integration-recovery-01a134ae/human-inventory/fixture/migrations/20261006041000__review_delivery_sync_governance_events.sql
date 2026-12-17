-- Batch 2 of the receipt-ledger consolidation: move
-- company_review_delivery_sync_events into the governed ledger as family
-- 'review_delivery', action 'review_delivery_sync_event'. This completes the
-- family that 20261004040000 started with the delivery receipt.
--
-- The single writer, review_delivery_store.rs synchronize_claimed_delivery,
-- now inserts into governance_events inside the same settle transaction. The
-- old name stays as a read-only projection view for its two SQL readers,
-- company_review_task_promotion_guard and company_review_promote_finding_task.
-- Both declare company_review_delivery_sync_events%ROWTYPE and read the
-- latest event per finding. The view keeps the table's column names, order and
-- types, so those declarations and the ORDER BY created_at DESC, id DESC
-- lookup work unchanged.
--
-- What the table enforced, and where it lives now:
--   * UNIQUE(company_id, sync_claim_id, sync_claim_generation,
--     finding_outcome_id): a unique partial index on the ledger.
--   * The remote_id, resolution_ref and synchronized_by CHECKs, and the three
--     RESTRICT FKs (fenced claim, batch connector identity, batch finding):
--     company_review_delivery_sync_governance_guard. It checks the FKs as
--     EXISTS lookups at insert.
--     - The RESTRICT on delete matters only for claims. Batches and batch
--       findings already refuse DELETE. A delete guard on
--       company_review_delivery_sync_claims replaces it, exempting the
--       company-erasure cascade.
--   * trg_review_sync_event_guard (live, actor-matched fenced claim, under
--     the per-batch advisory lock): carried into the same guard unchanged.
--   * Append-only: the ledger's own guard.
--   * Journal: the table was journaled. New events are journaled as ledger
--     rows. The registry row stays, so company_journal_source_digest can
--     still verify historical entries against the projection, which
--     reproduces the old rows exactly.
--
-- company_review_delivery_governance_guard (20261004040000) treated every
-- family='review_delivery' row as a connector receipt. It now skips the sync
-- action; its body is otherwise byte-for-byte the live definition.

-- ── 1. Guards ───────────────────────────────────────────────────────────────

CREATE OR REPLACE FUNCTION public.company_review_delivery_governance_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
DECLARE
    p JSONB := NEW.payload;
BEGIN
    -- The sync event shares the family and has its own guard below.
    IF NEW.action='review_delivery_sync_event'
       OR (NEW.action<>'review_delivery_connector_receipt'
           AND NEW.family<>'review_delivery') THEN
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

CREATE OR REPLACE FUNCTION public.company_review_delivery_sync_governance_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
DECLARE
    p JSONB := NEW.payload;
    keys TEXT[];
BEGIN
    IF NEW.action<>'review_delivery_sync_event' THEN
        RETURN NEW;
    END IF;
    SELECT array_agg(k ORDER BY k) INTO keys FROM jsonb_object_keys(p) AS k;
    IF NEW.family<>'review_delivery' OR NEW.origin<>'system'
       OR NEW.subject_type<>'review_delivery_batch'
       OR jsonb_typeof(p) IS DISTINCT FROM 'object'
       OR keys IS DISTINCT FROM ARRAY['account_id','acknowledged','connector_config_digest',
              'connector_id','delivery_batch_id','finding_outcome_id','provider','remote_id',
              'resolution_ref','resolved','schema','sync_claim_generation','sync_claim_id',
              'synchronized_by']
       OR p->>'schema' IS DISTINCT FROM 'company-os.review-delivery-sync-event/v1'
       OR NEW.subject_id IS DISTINCT FROM p->>'delivery_batch_id'
       OR NEW.actor IS DISTINCT FROM p->>'synchronized_by'
       OR jsonb_typeof(p->'acknowledged') IS DISTINCT FROM 'boolean'
       OR jsonb_typeof(p->'resolved') IS DISTINCT FROM 'boolean'
       OR jsonb_typeof(p->'sync_claim_generation') IS DISTINCT FROM 'number'
       OR jsonb_typeof(p->'provider') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p->'connector_config_digest') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p->'remote_id') IS DISTINCT FROM 'string'
       OR length(p->>'remote_id') NOT BETWEEN 1 AND 512
       OR jsonb_typeof(p->'synchronized_by') IS DISTINCT FROM 'string'
       OR length(p->>'synchronized_by') NOT BETWEEN 1 AND 256
       OR jsonb_typeof(p->'resolution_ref') NOT IN ('null','string')
       OR (jsonb_typeof(p->'resolution_ref')='string'
           AND (octet_length(p->>'resolution_ref') NOT BETWEEN 1 AND 512
                OR p->>'resolution_ref' ~ '[[:cntrl:]]')) THEN
        RAISE EXCEPTION 'review delivery sync governance event payload is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    -- The three RESTRICT FKs of the table, checked at insert. The UUID and
    -- BIGINT casts deliberately refuse malformed payloads.
    IF NOT EXISTS (
           SELECT 1 FROM public.company_review_delivery_sync_claims claim
            WHERE claim.company_id=NEW.company_id
              AND claim.id=(p->>'sync_claim_id')::UUID
              AND claim.delivery_batch_id=(p->>'delivery_batch_id')::UUID
              AND claim.connector_id=(p->>'connector_id')::UUID
              AND claim.account_id=(p->>'account_id')::UUID
              AND claim.provider=p->>'provider'
              AND claim.connector_config_digest=p->>'connector_config_digest'
              AND claim.remote_id=p->>'remote_id'
              AND claim.fence_generation=(p->>'sync_claim_generation')::BIGINT)
       OR NOT EXISTS (
           SELECT 1 FROM public.company_review_delivery_batches batch
            WHERE batch.company_id=NEW.company_id
              AND batch.id=(p->>'delivery_batch_id')::UUID
              AND batch.connector_id=(p->>'connector_id')::UUID
              AND batch.account_id=(p->>'account_id')::UUID
              AND batch.provider=p->>'provider'
              AND batch.connector_config_digest=p->>'connector_config_digest')
       OR NOT EXISTS (
           SELECT 1 FROM public.company_review_delivery_batch_findings finding
            WHERE finding.company_id=NEW.company_id
              AND finding.delivery_batch_id=(p->>'delivery_batch_id')::UUID
              AND finding.finding_outcome_id=(p->>'finding_outcome_id')::UUID) THEN
        RAISE EXCEPTION 'review delivery sync event requires its claim, batch and finding'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    -- trg_review_sync_event_guard, unchanged.
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text||':'||(p->>'delivery_batch_id'),0));
    IF NOT EXISTS(
        SELECT 1 FROM public.company_review_delivery_sync_claims claim
         WHERE claim.company_id=NEW.company_id AND claim.id=(p->>'sync_claim_id')::UUID
           AND claim.delivery_batch_id=(p->>'delivery_batch_id')::UUID
           AND claim.fence_generation=(p->>'sync_claim_generation')::BIGINT
           AND claim.claimed_by=p->>'synchronized_by'
           AND claim.status='claimed' AND claim.lease_expires_at>clock_timestamp()) THEN
        RAISE EXCEPTION 'sync event requires the live actor-matched fenced claim';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER review_delivery_sync_governance_guard
    BEFORE INSERT ON public.governance_events_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_sync_governance_guard();

-- ── 2. Uniqueness and the latest-event lookup ───────────────────────────────

CREATE UNIQUE INDEX uq_review_delivery_sync_governance_event
    ON public.governance_events_stored
       (company_id, ((payload->>'sync_claim_id')::UUID),
        ((payload->>'sync_claim_generation')::BIGINT),
        ((payload->>'finding_outcome_id')::UUID))
    WHERE action='review_delivery_sync_event' AND family='review_delivery';
CREATE INDEX idx_review_delivery_sync_governance_batch
    ON public.governance_events_stored
       (company_id, (subject_id::UUID), ((payload->>'finding_outcome_id')::UUID), created_at DESC)
    WHERE action='review_delivery_sync_event' AND family='review_delivery';

-- ── 3. Lossless backfill ────────────────────────────────────────────────────
-- Historical rows were validated by the old guard at their own insert; the
-- live-claim check cannot hold for them now, so the backfill runs with the
-- new guard disabled and the verifier below proves every row exactly.

ALTER TABLE public.governance_events_stored
    DISABLE TRIGGER review_delivery_sync_governance_guard;
INSERT INTO public.governance_events_stored
    (id,company_id,actor,action,subject_type,subject_id,payload,origin,family,created_at)
SELECT r.id,r.company_id,r.synchronized_by,'review_delivery_sync_event',
       'review_delivery_batch',r.delivery_batch_id::text,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema','company-os.review-delivery-sync-event/v1'),
       'system','review_delivery',r.created_at
  FROM public.company_review_delivery_sync_events r;
ALTER TABLE public.governance_events_stored
    ENABLE TRIGGER review_delivery_sync_governance_guard;

CREATE TEMP TABLE review_delivery_sync_before ON COMMIT DROP AS
    SELECT * FROM public.company_review_delivery_sync_events;

DO $verify_review_delivery_sync_backfill$
BEGIN
    IF EXISTS (
        SELECT 1 FROM public.company_review_delivery_sync_events r
        LEFT JOIN public.governance_events_stored e ON e.id=r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system'
           OR e.family IS DISTINCT FROM 'review_delivery'
           OR e.action IS DISTINCT FROM 'review_delivery_sync_event'
           OR e.actor IS DISTINCT FROM r.synchronized_by
           OR e.subject_type IS DISTINCT FROM 'review_delivery_batch'
           OR e.subject_id IS DISTINCT FROM r.delivery_batch_id::text
           OR e.payload IS DISTINCT FROM
              ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema','company-os.review-delivery-sync-event/v1'))
    ) THEN
        RAISE EXCEPTION 'review delivery sync event backfill is not lossless';
    END IF;
END
$verify_review_delivery_sync_backfill$;

-- ── 4. Old relation becomes a projection ────────────────────────────────────

DROP TABLE public.company_review_delivery_sync_events;
-- Same column names, order and types as the table, so %ROWTYPE readers and
-- company_journal_source_digest see identical rows.
CREATE VIEW public.company_review_delivery_sync_events AS
SELECT e.id,e.company_id,
       e.subject_id::UUID AS delivery_batch_id,
       (e.payload->>'sync_claim_id')::UUID AS sync_claim_id,
       (e.payload->>'sync_claim_generation')::BIGINT AS sync_claim_generation,
       (e.payload->>'finding_outcome_id')::UUID AS finding_outcome_id,
       (e.payload->>'connector_id')::UUID AS connector_id,
       (e.payload->>'account_id')::UUID AS account_id,
       e.payload->>'provider' AS provider,
       e.payload->>'connector_config_digest' AS connector_config_digest,
       e.payload->>'remote_id' AS remote_id,
       (e.payload->>'acknowledged')::BOOLEAN AS acknowledged,
       (e.payload->>'resolved')::BOOLEAN AS resolved,
       e.payload->>'resolution_ref' AS resolution_ref,
       e.payload->>'synchronized_by' AS synchronized_by,
       e.created_at
  FROM public.governance_events_stored e
 WHERE e.action='review_delivery_sync_event' AND e.family='review_delivery';
REVOKE ALL ON public.company_review_delivery_sync_events FROM PUBLIC;
DO $grant_review_delivery_sync_reads$
DECLARE
    role_name TEXT;
BEGIN
    -- The table's SELECT grants; its runtime INSERT moved to governance_events.
    FOREACH role_name IN ARRAY ARRAY['hsm_company_runtime','hsm_company_readonly',
                                     'hsm_review_ledger_owner'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname=role_name) THEN
            EXECUTE format('GRANT SELECT ON public.company_review_delivery_sync_events TO %I',
                           role_name);
        END IF;
    END LOOP;
END
$grant_review_delivery_sync_reads$;

-- The claim FK was ON DELETE RESTRICT. Claims have no delete guard of their
-- own, so keep a claim with settled sync events from being deleted, except by
-- the company-erasure cascade (the 20260730090000 depth idiom).
CREATE OR REPLACE FUNCTION public.company_review_sync_claim_delete_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF pg_trigger_depth() > 1
       OR NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.governance_events_stored e
         WHERE e.company_id=OLD.company_id
           AND e.action='review_delivery_sync_event' AND e.family='review_delivery'
           AND (e.payload->>'sync_claim_id')::UUID=OLD.id
    ) THEN
        RAISE EXCEPTION 'sync claim has settled sync events and cannot be deleted'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN OLD;
END
$$;
CREATE TRIGGER trg_review_sync_claim_delete_guard
    BEFORE DELETE ON public.company_review_delivery_sync_claims
    FOR EACH ROW EXECUTE FUNCTION public.company_review_sync_claim_delete_guard();

DO $verify_review_delivery_sync_projection$
BEGIN
    IF EXISTS (SELECT * FROM review_delivery_sync_before
               EXCEPT SELECT * FROM public.company_review_delivery_sync_events)
       OR EXISTS (SELECT * FROM public.company_review_delivery_sync_events
                  EXCEPT SELECT * FROM review_delivery_sync_before) THEN
        RAISE EXCEPTION 'review delivery sync projection does not reproduce the moved rows';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.company_journal_tables
                    WHERE table_name='company_review_delivery_sync_events') THEN
        RAISE EXCEPTION 'review delivery sync events left the journal registry';
    END IF;
END
$verify_review_delivery_sync_projection$;
