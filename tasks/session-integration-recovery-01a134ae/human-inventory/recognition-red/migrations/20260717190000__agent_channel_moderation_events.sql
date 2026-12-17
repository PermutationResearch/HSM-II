-- Append-only visibility/retention facts; original channel messages remain immutable.
CREATE TABLE agent_channel_moderation_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    message_id UUID NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('hide','restore','expire')),
    actor TEXT NOT NULL CHECK (btrim(actor) <> ''),
    reason TEXT NOT NULL CHECK (char_length(reason) <= 512),
    receipt_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (company_id, message_id) REFERENCES agent_channel_messages(company_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_agent_channel_moderation_latest ON agent_channel_moderation_events(company_id, message_id, created_at DESC, id DESC);
CREATE OR REPLACE FUNCTION agent_channel_moderation_events_append_only() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'agent channel moderation events are append-only'; END $$ LANGUAGE plpgsql;
CREATE TRIGGER agent_channel_moderation_events_no_mutation BEFORE UPDATE OR DELETE ON agent_channel_moderation_events FOR EACH ROW EXECUTE FUNCTION agent_channel_moderation_events_append_only();
