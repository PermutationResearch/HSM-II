-- OptChat summary-tree memory for Company OS conversations
-- (src/company_os/chat_memory.rs, chat_memory_store.rs).
--
-- One memory per conversation scope:
--   'thread'  an AgentChat or bot (companion) thread; source chat_thread_messages
--   'room'    a bot-team room;                        source agent_channel_messages_stored
--             (the stored rows behind the retention-filtering agent_channel_messages
--             view; a message hidden by retention keeps its place in the log and
--             readers hide it, so sequence numbers never shift)
--
-- The source tables stay the conversation's authority. These two tables are
-- derived, append-only, and cascade with the thread/room and its messages, so
-- they share the tenant, erasure and retention of what they summarize:
--
--   conversation_memory_log    each source message once, with a dense 0-based
--                              per-scope sequence assigned in projection order.
--                              Summary nodes name messages by this sequence, so
--                              rows are insert-only and each insert must take
--                              the next number.
--   conversation_memory_nodes  node (level, idx) summarizes messages
--                              [idx*2^level, (idx+1)*2^level) in at most 512
--                              bytes. source_oldest_at is computed here from the
--                              log; readers hide a node once that time is past
--                              retention, and hide any node covering a message
--                              that moderation hid or expired.

CREATE TABLE public.conversation_memory_log (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    scope_kind          TEXT NOT NULL,
    scope_id            UUID NOT NULL,
    thread_id           UUID REFERENCES public.chat_threads(id) ON DELETE CASCADE,
    channel_id          UUID,
    seq                 BIGINT NOT NULL,
    thread_message_id   UUID REFERENCES public.chat_thread_messages(id) ON DELETE CASCADE,
    channel_message_id  UUID,
    kind                TEXT NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT conversation_memory_log_scope_chk CHECK (
        (scope_kind = 'thread' AND thread_id = scope_id AND channel_id IS NULL
            AND thread_message_id IS NOT NULL AND channel_message_id IS NULL)
        OR
        (scope_kind = 'room' AND channel_id = scope_id AND thread_id IS NULL
            AND channel_message_id IS NOT NULL AND thread_message_id IS NULL)
    ),
    CONSTRAINT conversation_memory_log_channel_fk
        FOREIGN KEY (company_id, channel_id)
        REFERENCES public.agent_channels(company_id, id) ON DELETE CASCADE,
    CONSTRAINT conversation_memory_log_channel_message_fk
        FOREIGN KEY (company_id, channel_message_id)
        REFERENCES public.agent_channel_messages_stored(company_id, id) ON DELETE CASCADE,
    CONSTRAINT conversation_memory_log_seq_chk CHECK (seq >= 0),
    CONSTRAINT conversation_memory_log_kind_chk CHECK (kind IN ('user', 'talk')),
    CONSTRAINT conversation_memory_log_seq_uq UNIQUE (scope_kind, scope_id, seq)
);

CREATE UNIQUE INDEX conversation_memory_log_thread_message_uq
    ON public.conversation_memory_log(thread_message_id) WHERE thread_message_id IS NOT NULL;
CREATE UNIQUE INDEX conversation_memory_log_channel_message_uq
    ON public.conversation_memory_log(channel_message_id) WHERE channel_message_id IS NOT NULL;

CREATE TABLE public.conversation_memory_nodes (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    scope_kind         TEXT NOT NULL,
    scope_id           UUID NOT NULL,
    thread_id          UUID REFERENCES public.chat_threads(id) ON DELETE CASCADE,
    channel_id         UUID,
    level              SMALLINT NOT NULL,
    idx                BIGINT NOT NULL,
    summary_text       TEXT NOT NULL,
    source             TEXT NOT NULL,
    algorithm_version  TEXT NOT NULL,
    source_oldest_at   TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT conversation_memory_nodes_scope_chk CHECK (
        (scope_kind = 'thread' AND thread_id = scope_id AND channel_id IS NULL)
        OR (scope_kind = 'room' AND channel_id = scope_id AND thread_id IS NULL)
    ),
    CONSTRAINT conversation_memory_nodes_channel_fk
        FOREIGN KEY (company_id, channel_id)
        REFERENCES public.agent_channels(company_id, id) ON DELETE CASCADE,
    CONSTRAINT conversation_memory_nodes_level_chk CHECK (level BETWEEN 0 AND 62),
    CONSTRAINT conversation_memory_nodes_idx_chk CHECK (idx >= 0),
    CONSTRAINT conversation_memory_nodes_text_chk
        CHECK (octet_length(summary_text) BETWEEN 1 AND 512),
    CONSTRAINT conversation_memory_nodes_source_chk
        CHECK (source IN ('verbatim', 'compressor', 'fallback')),
    CONSTRAINT conversation_memory_nodes_algorithm_chk
        CHECK (algorithm_version = 'optchat-v1'),
    CONSTRAINT conversation_memory_nodes_position_uq UNIQUE (scope_kind, scope_id, level, idx)
);

CREATE OR REPLACE FUNCTION public.conversation_memory_scope_company(
    p_scope_kind TEXT,
    p_scope_id UUID
) RETURNS UUID
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT CASE p_scope_kind
        WHEN 'thread' THEN (SELECT company_id FROM public.chat_threads WHERE id = p_scope_id)
        WHEN 'room' THEN (SELECT company_id FROM public.agent_channels WHERE id = p_scope_id)
    END
$$;

CREATE OR REPLACE FUNCTION public.conversation_memory_log_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    source_ok BOOLEAN;
    next_seq BIGINT;
BEGIN
    IF public.conversation_memory_scope_company(NEW.scope_kind, NEW.scope_id)
           IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION 'conversation memory scope must belong to the memory company'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.scope_kind = 'thread' THEN
        SELECT message.role IN ('user', 'assistant')
               AND (message.role = 'user') = (NEW.kind = 'user')
          INTO source_ok
          FROM public.chat_thread_messages AS message
         WHERE message.id = NEW.thread_message_id AND message.thread_id = NEW.thread_id;
    ELSE
        SELECT TRUE INTO source_ok
          FROM public.agent_channel_messages_stored AS message
         WHERE message.company_id = NEW.company_id
           AND message.id = NEW.channel_message_id
           AND message.channel_id = NEW.channel_id;
    END IF;
    IF source_ok IS NOT TRUE THEN
        RAISE EXCEPTION 'conversation memory log entry must name a message of its scope with the matching kind'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT COALESCE(max(entry.seq) + 1, 0) INTO next_seq
      FROM public.conversation_memory_log AS entry
     WHERE entry.scope_kind = NEW.scope_kind AND entry.scope_id = NEW.scope_id;
    IF NEW.seq <> next_seq THEN
        RAISE EXCEPTION 'conversation memory log sequence must be dense: expected %, got %', next_seq, NEW.seq
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER conversation_memory_log_validate_insert_trg
    BEFORE INSERT ON public.conversation_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.conversation_memory_log_validate_insert();

CREATE OR REPLACE FUNCTION public.conversation_memory_nodes_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    oldest TIMESTAMPTZ;
    child_count INTEGER;
BEGIN
    IF public.conversation_memory_scope_company(NEW.scope_kind, NEW.scope_id)
           IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION 'conversation memory scope must belong to the memory company'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.level = 0 THEN
        SELECT COALESCE(thread_message.created_at, channel_message.created_at) INTO oldest
          FROM public.conversation_memory_log AS entry
          LEFT JOIN public.chat_thread_messages AS thread_message
            ON thread_message.id = entry.thread_message_id
          LEFT JOIN public.agent_channel_messages_stored AS channel_message
            ON channel_message.company_id = entry.company_id
           AND channel_message.id = entry.channel_message_id
         WHERE entry.scope_kind = NEW.scope_kind AND entry.scope_id = NEW.scope_id
           AND entry.seq = NEW.idx;
        IF oldest IS NULL THEN
            RAISE EXCEPTION 'conversation memory leaf must summarize a logged message'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT count(*), min(child.source_oldest_at) INTO child_count, oldest
          FROM public.conversation_memory_nodes AS child
         WHERE child.scope_kind = NEW.scope_kind AND child.scope_id = NEW.scope_id
           AND child.level = NEW.level - 1
           AND child.idx IN (NEW.idx * 2, NEW.idx * 2 + 1);
        IF child_count <> 2 THEN
            RAISE EXCEPTION 'conversation memory merge requires both child summaries'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    NEW.source_oldest_at := oldest;
    RETURN NEW;
END
$$;

CREATE TRIGGER conversation_memory_nodes_validate_insert_trg
    BEFORE INSERT ON public.conversation_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.conversation_memory_nodes_validate_insert();

-- Insert-only; rows go only when their thread, room or company is erased (the
-- cascade is exempt by trigger depth, the 20260730090000 idiom).
CREATE OR REPLACE FUNCTION public.conversation_memory_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1
        OR public.conversation_memory_scope_company(OLD.scope_kind, OLD.scope_id) IS NULL
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER conversation_memory_log_append_only
    BEFORE UPDATE OR DELETE ON public.conversation_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.conversation_memory_forbid_mutation();
CREATE TRIGGER conversation_memory_nodes_append_only
    BEFORE UPDATE OR DELETE ON public.conversation_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.conversation_memory_forbid_mutation();

ALTER TABLE public.conversation_memory_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.conversation_memory_log FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.conversation_memory_log
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.conversation_memory_nodes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.conversation_memory_nodes FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.conversation_memory_nodes
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.conversation_memory_log FROM PUBLIC;
REVOKE ALL ON public.conversation_memory_nodes FROM PUBLIC;
GRANT SELECT, INSERT ON public.conversation_memory_log TO hsm_company_runtime;
GRANT SELECT, INSERT ON public.conversation_memory_nodes TO hsm_company_runtime;

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('conversation_memory_log', '20261007210000'),
       ('conversation_memory_nodes', '20261007210000');

-- tests/company_journal.rs requires this exact trigger name on every
-- journaled table.
CREATE TRIGGER company_journal_enqueue
    AFTER INSERT ON public.conversation_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();
CREATE TRIGGER company_journal_enqueue
    AFTER INSERT ON public.conversation_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

COMMENT ON TABLE public.conversation_memory_log IS
    'Dense 0-based sequence over a thread''s or room''s messages for the OptChat summary tree. Derived; chat_thread_messages / agent_channel_messages stay authoritative.';
COMMENT ON TABLE public.conversation_memory_nodes IS
    'Append-only OptChat summaries: node (level, idx) covers log messages [idx*2^level, (idx+1)*2^level) of its scope. Hidden by readers past retention or over moderated messages.';
