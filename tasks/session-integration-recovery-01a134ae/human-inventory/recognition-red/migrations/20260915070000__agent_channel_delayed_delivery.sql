-- Delayed delivery on the agent coordination channel (bead
-- hsm-runtime-parity-sagent-5pxt.4).
-- Numbered after the existing 20260915060000 migration to keep SQLx IDs unique.
--
-- A message may be sent now and become visible later. `deliver_at` is set by
-- the sender at insert (default: immediately) and never changes; every
-- model-facing read (replay since a sequence, reply lookup, overdue acks)
-- excludes rows whose delivery time has not arrived. The message still holds
-- its gapless sequence and its send receipt from the moment it was sent.
--
-- `agent_channel_messages` is the retention view over
-- `agent_channel_messages_stored` (20260801090000); inserts route through the
-- view, so the column is added to the stored table and the view is
-- re-created with the new column and the retention predicate unchanged.
ALTER TABLE agent_channel_messages_stored
    ADD COLUMN IF NOT EXISTS deliver_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp();
CREATE INDEX IF NOT EXISTS agent_channel_messages_channel_deliver_at
    ON agent_channel_messages_stored(company_id, channel_id, deliver_at);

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
    signature_base64,
    deliver_at
   FROM agent_channel_messages_stored m
  WHERE COALESCE(created_at > company_retention_cutoff(company_id, 'messages'::text), true);

COMMENT ON COLUMN agent_channel_messages_stored.deliver_at IS
    'When the message becomes visible to readers; equals created_at for an immediate send. Set at insert, never changed.';
