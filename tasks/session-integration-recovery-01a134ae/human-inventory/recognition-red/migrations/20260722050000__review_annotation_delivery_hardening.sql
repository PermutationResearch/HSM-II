-- Independent-review hardening for canonical annotation delivery (hsm-fle).
--
-- The channel message, its sender, and its idempotency identity are one
-- immutable semantic binding. Once an annotation records that binding it may
-- never be cleared or redirected. Application delivery composes message,
-- receipt, and annotation linkage in one PostgreSQL transaction.

CREATE UNIQUE INDEX uq_agent_channel_messages_review_binding
    ON agent_channel_messages(
        company_id,
        channel_id,
        id,
        sender,
        idempotency_key
    );

ALTER TABLE company_os_review_annotations
    ADD CONSTRAINT review_annotations_delivery_semantic_fk
    FOREIGN KEY (
        company_id,
        delivery_channel_id,
        delivery_message_id,
        principal,
        delivery_idempotency_key
    )
    REFERENCES agent_channel_messages(
        company_id,
        channel_id,
        id,
        sender,
        idempotency_key
    );

CREATE OR REPLACE FUNCTION review_annotation_delivery_append_only()
RETURNS trigger AS $$
BEGIN
    IF OLD.delivery_message_id IS NOT NULL
       AND ROW(
           NEW.delivery_channel_id,
           NEW.delivery_message_id,
           NEW.delivery_recipient,
           NEW.delivery_idempotency_key,
           NEW.delivered_at
       ) IS DISTINCT FROM ROW(
           OLD.delivery_channel_id,
           OLD.delivery_message_id,
           OLD.delivery_recipient,
           OLD.delivery_idempotency_key,
           OLD.delivered_at
       ) THEN
        RAISE EXCEPTION 'review annotation delivery binding is append-only';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER review_annotation_delivery_append_only
    BEFORE UPDATE ON company_os_review_annotations
    FOR EACH ROW EXECUTE FUNCTION review_annotation_delivery_append_only();
