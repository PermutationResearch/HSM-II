-- Durable Company OS agent coordination channel (bead hsm-agent-coordination-channel-hsn,
-- runtime program Task 13A).
--
-- IRC/mail-style direct/group/thread/broadcast messaging for agents, as a
-- coordination PROJECTION only: Beads remains task/dependency authority and
-- dialogue storage remains conversation authority. Bead ID is the canonical
-- work-thread correlation key. Every envelope is company/task/run/attempt
-- scoped; messages are append-only with a monotonic per-channel sequence,
-- idempotent send, an explicit delivery cursor + acknowledgement, and
-- advisory expiring presence. task_id/run_id are scope columns, NOT foreign
-- keys — the channel must never entangle or gate task/run authority (and this
-- deliberately keeps the tasks(company_id,id) drift-guard test untouched).

CREATE TABLE agent_channels (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    -- Named-channel name; NULL for direct/task_thread/broadcast.
    name            TEXT,
    -- Direct-channel canonical member pair "a b" (sorted); NULL otherwise.
    direct_key      TEXT,
    -- Task-thread correlation key (Bead ID); NULL otherwise.
    bead_id         TEXT,
    -- Per-channel monotonic sequence allocator (row-locked on send).
    next_seq        BIGINT NOT NULL DEFAULT 0,
    created_by      TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT agent_channels_kind_chk
        CHECK (kind IN ('direct', 'named', 'task_thread', 'broadcast')),
    CONSTRAINT agent_channels_bead_id_chk
        CHECK (bead_id IS NULL OR bead_id ~ '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'),
    CONSTRAINT agent_channels_created_by_chk CHECK (btrim(created_by) <> ''),
    -- Each kind must carry exactly its own discriminator.
    CONSTRAINT agent_channels_named_shape
        CHECK (kind <> 'named' OR (name IS NOT NULL AND btrim(name) <> '')),
    CONSTRAINT agent_channels_direct_shape
        CHECK (kind <> 'direct' OR direct_key IS NOT NULL),
    CONSTRAINT agent_channels_task_shape
        CHECK (kind <> 'task_thread' OR bead_id IS NOT NULL)
);

-- One channel per identity within a company.
CREATE UNIQUE INDEX uq_agent_channels_named
    ON agent_channels(company_id, name) WHERE kind = 'named';
CREATE UNIQUE INDEX uq_agent_channels_direct
    ON agent_channels(company_id, direct_key) WHERE kind = 'direct';
CREATE UNIQUE INDEX uq_agent_channels_task
    ON agent_channels(company_id, bead_id) WHERE kind = 'task_thread';
CREATE INDEX idx_agent_channels_company ON agent_channels(company_id, kind);
-- Composite unique for the tenant-scoped message FK below.
CREATE UNIQUE INDEX uq_agent_channels_company_id_id ON agent_channels(company_id, id);

CREATE TABLE agent_channel_messages (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    channel_id      UUID NOT NULL,
    sequence        BIGINT NOT NULL,
    sender          TEXT NOT NULL,
    -- Idempotent send key (sender-supplied, unique per company).
    idempotency_key TEXT NOT NULL,
    body            TEXT NOT NULL,
    -- Attachment REFERENCES only (e.g. vault/artifact pointers); never blobs.
    attachment_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
    -- Envelope scope (projection columns; not authority FKs).
    task_id         UUID,
    run_id          UUID,
    attempt         INTEGER,
    bead_id         TEXT,
    receipt_id      UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT agent_channel_messages_sender_chk CHECK (btrim(sender) <> ''),
    CONSTRAINT agent_channel_messages_idem_chk CHECK (btrim(idempotency_key) <> ''),
    -- Bounded body (16 KiB) — long content belongs in dialogue storage/artifacts.
    CONSTRAINT agent_channel_messages_body_bound CHECK (char_length(body) <= 16384),
    CONSTRAINT agent_channel_messages_attach_is_array
        CHECK (jsonb_typeof(attachment_refs) = 'array'),
    CONSTRAINT agent_channel_messages_attach_bound
        CHECK (jsonb_array_length(attachment_refs) <= 32),
    CONSTRAINT agent_channel_messages_channel_tenant_fk
        FOREIGN KEY (company_id, channel_id) REFERENCES agent_channels(company_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX uq_agent_channel_messages_seq
    ON agent_channel_messages(company_id, channel_id, sequence);
CREATE UNIQUE INDEX uq_agent_channel_messages_idem
    ON agent_channel_messages(company_id, idempotency_key);
CREATE INDEX idx_agent_channel_messages_channel
    ON agent_channel_messages(company_id, channel_id, sequence);
CREATE INDEX idx_agent_channel_messages_bead
    ON agent_channel_messages(company_id, bead_id) WHERE bead_id IS NOT NULL;
CREATE UNIQUE INDEX uq_agent_channel_messages_company_id_id
    ON agent_channel_messages(company_id, id);

-- Per-(channel, principal) delivery cursor for durable reconnect/replay.
CREATE TABLE agent_channel_cursors (
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    channel_id           UUID NOT NULL,
    principal            TEXT NOT NULL,
    delivered_through    BIGINT NOT NULL DEFAULT 0,
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, channel_id, principal),
    CONSTRAINT agent_channel_cursors_principal_chk CHECK (btrim(principal) <> ''),
    CONSTRAINT agent_channel_cursors_channel_tenant_fk
        FOREIGN KEY (company_id, channel_id) REFERENCES agent_channels(company_id, id) ON DELETE CASCADE
);

-- Explicit acknowledgement (one per message per principal). Append-only.
CREATE TABLE agent_channel_acks (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    channel_id      UUID NOT NULL,
    message_id      UUID NOT NULL,
    principal       TEXT NOT NULL,
    receipt_id      UUID,
    acked_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT agent_channel_acks_principal_chk CHECK (btrim(principal) <> ''),
    CONSTRAINT agent_channel_acks_message_tenant_fk
        FOREIGN KEY (company_id, message_id) REFERENCES agent_channel_messages(company_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX uq_agent_channel_acks
    ON agent_channel_acks(company_id, message_id, principal);
CREATE INDEX idx_agent_channel_acks_msg ON agent_channel_acks(company_id, message_id);

-- Advisory, expiring presence/heartbeat (NOT authority for scheduling).
CREATE TABLE agent_channel_presence (
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    channel_id      UUID NOT NULL,
    principal       TEXT NOT NULL,
    last_heartbeat  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at      TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (company_id, channel_id, principal),
    CONSTRAINT agent_channel_presence_channel_tenant_fk
        FOREIGN KEY (company_id, channel_id) REFERENCES agent_channels(company_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_agent_channel_presence_live
    ON agent_channel_presence(company_id, channel_id, expires_at);

-- Append-only guard: messages and acks are never mutated in place.
CREATE OR REPLACE FUNCTION agent_channel_forbid_update() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'agent channel messages and acks are append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER agent_channel_messages_append_only
    BEFORE UPDATE ON agent_channel_messages
    FOR EACH ROW EXECUTE FUNCTION agent_channel_forbid_update();
CREATE TRIGGER agent_channel_acks_append_only
    BEFORE UPDATE ON agent_channel_acks
    FOR EACH ROW EXECUTE FUNCTION agent_channel_forbid_update();
