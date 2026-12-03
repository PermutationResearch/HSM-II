-- Deterministic per-message ordering for immutable moderation/retention facts.
-- Do not infer the latest event from wall-clock time or random UUID order:
-- concurrent transactions may share a timestamp. New writers lock the parent
-- message and allocate this sequence under that lock.
ALTER TABLE agent_channel_moderation_events
    ADD COLUMN sequence BIGINT;

WITH ordered AS (
    SELECT id,
           row_number() OVER (
               PARTITION BY company_id, message_id
               ORDER BY created_at, id
           ) - 1 AS sequence
    FROM agent_channel_moderation_events
)
UPDATE agent_channel_moderation_events event
   SET sequence = ordered.sequence
  FROM ordered
 WHERE event.id = ordered.id;

ALTER TABLE agent_channel_moderation_events
    ALTER COLUMN sequence SET NOT NULL;

CREATE UNIQUE INDEX uq_agent_channel_moderation_event_sequence
    ON agent_channel_moderation_events(company_id, message_id, sequence);

DROP INDEX idx_agent_channel_moderation_latest;
CREATE INDEX idx_agent_channel_moderation_latest
    ON agent_channel_moderation_events(company_id, message_id, sequence DESC);
