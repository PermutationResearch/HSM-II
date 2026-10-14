-- Attributable signatures on human override records (bead
-- hsm-collab-layer-trustworthy-core-eoqe.1, item 3).
--
-- `hitl_override_events` is the record an operator reads when auditing why an
-- automated action was permitted. 20260805120000 made it append-only, which
-- stops the row being edited after the fact. That is necessary and not
-- sufficient: it proves the row has not changed since insertion, not that the
-- human it names actually authorised anything. Only a signature the server
-- cannot produce does that.
--
-- Columns are nullable because enforcement is opt-in per company at this
-- stage. Unsigned overrides are still accepted by default — deliberately, so
-- the lane can be adopted incrementally — and the default is pinned by a test
-- framed as a known gap, following the pattern tbh.1 used for
-- `enforce_delegation`. When the default flips, that assertion fails and the
-- failure is the signal that the posture moved rather than a regression.

ALTER TABLE hitl_override_events
    ADD COLUMN IF NOT EXISTS signing_key_id TEXT,
    ADD COLUMN IF NOT EXISTS signature_base64 TEXT;

-- A half-populated pair is always a bug: it means one of the two writes was
-- lost, and a key id without a signature reads as "signed" to a careless query.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'hitl_override_events_signature_pair_check'
    ) THEN
        ALTER TABLE hitl_override_events
            ADD CONSTRAINT hitl_override_events_signature_pair_check
            CHECK (
                (signing_key_id IS NULL AND signature_base64 IS NULL)
                OR (signing_key_id IS NOT NULL AND signature_base64 IS NOT NULL)
            );
    END IF;
END
$$;

-- Lets an auditor find the unsigned records cheaply, which is the question
-- worth asking while adoption is partial.
CREATE INDEX IF NOT EXISTS hitl_override_events_unsigned_idx
    ON hitl_override_events (company_id, created_at DESC)
    WHERE signing_key_id IS NULL;

COMMENT ON COLUMN hitl_override_events.signing_key_id IS
    'company_signing_keys.key_id of the principal that signed this override. NULL means the override predates signing or the company has not enabled enforcement.';
COMMENT ON COLUMN hitl_override_events.signature_base64 IS
    'Detached Ed25519 signature over DOMAIN_HITL_OVERRIDE || company_id || sha256(canonical payload). Verified against created_at, which is server-assigned.';
