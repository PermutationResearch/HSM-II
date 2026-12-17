-- Canonical agent-channel delivery for review annotations (bead hsm-fle).
--
-- Delivery is an inert projection onto one existing agent_channel message.
-- The channel remains authoritative for membership, sequencing, reconnect,
-- moderation, and acknowledgement. Nothing here represents approval.

ALTER TABLE company_os_review_annotations
    ADD COLUMN principal TEXT,
    ADD COLUMN delivery_channel_id UUID,
    ADD COLUMN delivery_message_id UUID,
    ADD COLUMN delivery_recipient TEXT,
    ADD COLUMN delivery_idempotency_key TEXT,
    ADD COLUMN delivered_at TIMESTAMPTZ;

-- Older rows predate a distinct authenticated principal. Preserve their
-- existing actor identity without inventing a new authority claim.
UPDATE company_os_review_annotations
SET principal = agent_id;

ALTER TABLE company_os_review_annotations
    ALTER COLUMN principal SET NOT NULL,
    ADD CONSTRAINT review_annotations_principal_chk
        CHECK (length(principal) BETWEEN 1 AND 256 AND principal = btrim(principal)),
    ADD CONSTRAINT review_annotations_delivery_recipient_chk
        CHECK (
            delivery_recipient IS NULL
            OR (length(delivery_recipient) BETWEEN 1 AND 256
                AND delivery_recipient = btrim(delivery_recipient))
        ),
    ADD CONSTRAINT review_annotations_delivery_key_chk
        CHECK (
            delivery_idempotency_key IS NULL
            OR (
                octet_length(delivery_idempotency_key) BETWEEN 1 AND 128
                AND delivery_idempotency_key ~ '^[!-~]+$'
            )
        ),
    ADD CONSTRAINT review_annotations_delivery_complete_chk
        CHECK (
            (delivery_channel_id IS NULL
             AND delivery_message_id IS NULL
             AND delivery_recipient IS NULL
             AND delivery_idempotency_key IS NULL
             AND delivered_at IS NULL)
            OR
            (lifecycle_state = 'submitted'
             AND delivery_channel_id IS NOT NULL
             AND delivery_message_id IS NOT NULL
             AND delivery_recipient IS NOT NULL
             AND delivery_idempotency_key IS NOT NULL
             AND delivered_at IS NOT NULL)
        ),
    ADD CONSTRAINT review_annotations_delivery_message_fk
        FOREIGN KEY (company_id, delivery_channel_id, delivery_message_id)
        REFERENCES agent_channel_messages(company_id, channel_id, id);

CREATE UNIQUE INDEX uq_review_annotations_delivery_idempotency
    ON company_os_review_annotations(company_id, delivery_idempotency_key)
    WHERE delivery_idempotency_key IS NOT NULL;

CREATE UNIQUE INDEX uq_review_annotations_delivery_message
    ON company_os_review_annotations(company_id, delivery_message_id)
    WHERE delivery_message_id IS NOT NULL;
