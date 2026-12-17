-- Per-actor cryptographic identity for the agent coordination channel
-- (bead hsm-collab-layer-trustworthy-core-eoqe.2).
--
-- `agent_channel` is already an append-only ledger with a monotonic per-channel
-- sequence, delivery cursors, explicit acks and `authored_channel_*` receipts
-- minted in the same transaction. What it cannot do is prove WHO wrote a
-- message: `sender` is a text label the writing process chose, so every
-- attribution in the room rests on trusting that process. A signature the
-- server cannot produce is what turns a label into evidence.
--
-- Two changes, both additive:
--
-- 1. Messages carry an optional detached signature over the author's asserted
--    facts, verified against company_signing_keys at send time.
--
-- 2. Channel members carry a principal_kind, so a human can be seated in the
--    same channel as an agent rather than the membership table implicitly
--    meaning "agents only". This is the structural half of "humans and agents
--    in the same room"; the enrollment half (WebAuthn) is eoqe.3.
--
-- What the signature covers is deliberately only what the author can know when
-- signing: channel, body, idempotency key and reply target. `sequence` and
-- `created_at` are assigned by the database during the insert, so a signer
-- cannot commit to them, and they are not the author's claim anyway — the
-- claim is "I wrote this text, in this channel, under this idempotency key".

ALTER TABLE agent_channel_messages_stored
    ADD COLUMN IF NOT EXISTS signing_key_id TEXT,
    ADD COLUMN IF NOT EXISTS signature_base64 TEXT;

-- A half-populated pair reads as "signed" to a careless query while proving
-- nothing. Same pairing rule as hitl_override_events.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'agent_channel_messages_signature_pair_check'
    ) THEN
        ALTER TABLE agent_channel_messages_stored
            ADD CONSTRAINT agent_channel_messages_signature_pair_check
            CHECK (
                (signing_key_id IS NULL AND signature_base64 IS NULL)
                OR (signing_key_id IS NOT NULL AND signature_base64 IS NOT NULL)
            );
    END IF;
END
$$;

-- The read view must expose the new columns or the send path cannot write them:
-- `agent_channel_messages` is a simple updatable view and inserts route through
-- it. Retention predicate preserved exactly as-is.
CREATE OR REPLACE VIEW agent_channel_messages AS
 SELECT id,
    company_id,
    channel_id,
    sequence,
    sender,
    idempotency_key,
    body,
    attachment_refs,
    task_id,
    run_id,
    attempt,
    bead_id,
    receipt_id,
    created_at,
    reply_to_message_id,
    signing_key_id,
    signature_base64
   FROM agent_channel_messages_stored m
  WHERE COALESCE(created_at > company_retention_cutoff(company_id, 'messages'::text), true);

-- Lets an operator find the unattributable messages cheaply while adoption is
-- partial — the question actually worth asking of a partly-signed room.
CREATE INDEX IF NOT EXISTS agent_channel_messages_unsigned_idx
    ON agent_channel_messages_stored (company_id, channel_id, sequence DESC)
    WHERE signing_key_id IS NULL;

COMMENT ON COLUMN agent_channel_messages_stored.signature_base64 IS
    'Detached Ed25519 signature over DOMAIN_CHANNEL_MESSAGE || company_id || sha256(canonical payload). Verified at send against created_at, which is server-assigned. See company_os::agent_channel::channel_message_signing_payload.';

-- ── Seat humans alongside agents ────────────────────────────────────────────
--
-- Defaults to 'company_agent' so every existing membership keeps its current
-- meaning. The kinds match company_signing_keys.principal_kind, so a member and
-- their key describe the same principal without a translation layer.

ALTER TABLE agent_channel_members
    ADD COLUMN IF NOT EXISTS principal_kind TEXT NOT NULL DEFAULT 'company_agent';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'agent_channel_members_principal_kind_check'
    ) THEN
        ALTER TABLE agent_channel_members
            ADD CONSTRAINT agent_channel_members_principal_kind_check
            CHECK (principal_kind IN ('company_agent', 'human', 'service'));
    END IF;
END
$$;

COMMENT ON COLUMN agent_channel_members.principal_kind IS
    'Whether this member is an agent, a human, or a service. Membership is otherwise identical — the room does not privilege one kind over another (bead hsm-collab-layer-trustworthy-core-eoqe.2).';
