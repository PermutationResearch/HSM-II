-- Explicit message-to-message reply relationships for durable agent channels.
-- The composite key prevents a reply from crossing either company or channel;
-- application validation reports that refusal before allocating a sequence or
-- governance receipt.

ALTER TABLE agent_channel_messages
    ADD COLUMN reply_to_message_id UUID;

CREATE UNIQUE INDEX uq_agent_channel_messages_company_channel_id
    ON agent_channel_messages(company_id, channel_id, id);

ALTER TABLE agent_channel_messages
    ADD CONSTRAINT agent_channel_messages_reply_tenant_fk
    FOREIGN KEY (company_id, channel_id, reply_to_message_id)
    REFERENCES agent_channel_messages(company_id, channel_id, id);

CREATE INDEX idx_agent_channel_messages_reply
    ON agent_channel_messages(company_id, reply_to_message_id)
    WHERE reply_to_message_id IS NOT NULL;
