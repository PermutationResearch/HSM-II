-- Bead hsm-company-retention-policies-unenforced-bil, closing slice: the
-- policy vocabulary may only promise what the system runs.
--
-- The bead's founding defect was a surface that reads as a guarantee that
-- data ages out while nothing ages it out. 20260801060000-20260801090000
-- fixed reads (view substitution) and 20260804180000 added the physical
-- collector -- but the ACTION vocabulary could still write three promises the
-- runtime does not keep:
--
--   * action='delete' on runs or governance_events. Structurally impossible:
--     governance_events_stored carries an append-only trigger that rejects
--     DELETE, and settled runs are pinned by RESTRICT / NO ACTION FKs from
--     terminal receipts and the VCS ledgers. The collector skips both, so the
--     policy row would sit there promising a deletion that never happens --
--     the original defect at smaller scale.
--   * action='anonymize' on anything. No writer anonymizes any subject; the
--     value was vocabulary without an implementation.
--
-- This migration replaces the action CHECK so those rows cannot exist:
--
--   * 'delete'  -> only on the collectable subjects (memory, messages,
--                  artifacts), where the retention collector physically
--                  reclaims rows and receipts the deletion;
--   * 'archive' -> any subject. Its authoritative meaning today: the row is
--                  RETAINED IN PLACE, outside the read path -- the *_stored
--                  base table is the archive tier. This is what read-time
--                  expiry already delivers for every subject, so the promise
--                  is kept by construction. A future tiered-archival worker
--                  (e.g. S3 segments) would be a strictly stronger
--                  implementation of the same promise, not a semantic change.
--                  In particular this is the ONLY writable action for runs and
--                  governance_events, which preserves the read-expiry
--                  capability 20260801090000 shipped for them;
--   * 'anonymize' -> rejected until an anonymization worker exists.
--
-- The table held zero rows on the live server when this was authored. If a
-- deployment has since written a row this constraint forbids, the migration
-- fails loudly at ADD CONSTRAINT -- surfacing an already-broken promise is
-- the desired outcome, not an error to engineer around.

ALTER TABLE company_retention_policies
    DROP CONSTRAINT company_retention_policies_action_chk;

ALTER TABLE company_retention_policies
    ADD CONSTRAINT company_retention_policies_action_capability_chk
    CHECK (
        (action = 'delete' AND subject_type IN ('memory', 'messages', 'artifacts'))
        OR action = 'archive'
    );
