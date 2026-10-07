-- OptChat summary-tree memory for AgentChat threads (src/company_os/chat_memory.rs).
--
-- chat_thread_messages stays the conversation's authority. These two tables
-- are derived from it, append-only, and live with the thread so they share its
-- tenant, erasure cascade and retention:
--
--   chat_thread_memory_log    the thread's user/assistant messages with a dense
--                             0-based sequence, assigned in projection order.
--                             A summary node names messages by this sequence,
--                             so it must never shift: rows are insert-only and
--                             each insert must take the next number.
--   chat_thread_memory_nodes  node (level, idx) summarizes messages
--                             [idx*2^level, (idx+1)*2^level) in at most 512 bytes.
--                             source_oldest_at is computed here from the log, so
--                             a summary is hidden (by the reader) as soon as its
--                             oldest source passes company_retention_cutoff.

CREATE TABLE public.chat_thread_memory_log (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id   UUID NOT NULL REFERENCES public.chat_threads(id) ON DELETE CASCADE,
    seq         BIGINT NOT NULL,
    message_id  UUID NOT NULL REFERENCES public.chat_thread_messages(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT chat_thread_memory_log_seq_chk CHECK (seq >= 0),
    CONSTRAINT chat_thread_memory_log_kind_chk CHECK (kind IN ('user', 'talk')),
    CONSTRAINT chat_thread_memory_log_seq_uq UNIQUE (thread_id, seq),
    CONSTRAINT chat_thread_memory_log_message_uq UNIQUE (message_id)
);

CREATE TABLE public.chat_thread_memory_nodes (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id          UUID NOT NULL REFERENCES public.chat_threads(id) ON DELETE CASCADE,
    level              SMALLINT NOT NULL,
    idx                BIGINT NOT NULL,
    summary_text       TEXT NOT NULL,
    source             TEXT NOT NULL,
    algorithm_version  TEXT NOT NULL,
    source_oldest_at   TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT chat_thread_memory_nodes_level_chk CHECK (level BETWEEN 0 AND 62),
    CONSTRAINT chat_thread_memory_nodes_idx_chk CHECK (idx >= 0),
    CONSTRAINT chat_thread_memory_nodes_text_chk
        CHECK (octet_length(summary_text) BETWEEN 1 AND 512),
    CONSTRAINT chat_thread_memory_nodes_source_chk
        CHECK (source IN ('verbatim', 'compressor', 'fallback')),
    CONSTRAINT chat_thread_memory_nodes_algorithm_chk
        CHECK (algorithm_version = 'optchat-v1'),
    CONSTRAINT chat_thread_memory_nodes_position_uq UNIQUE (thread_id, level, idx)
);

CREATE OR REPLACE FUNCTION public.chat_thread_memory_log_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    thread_company UUID;
    message_role TEXT;
    next_seq BIGINT;
BEGIN
    SELECT thread.company_id INTO thread_company
      FROM public.chat_threads AS thread
     WHERE thread.id = NEW.thread_id;
    IF thread_company IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION 'chat memory thread must belong to the memory company'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT message.role INTO message_role
      FROM public.chat_thread_messages AS message
     WHERE message.id = NEW.message_id AND message.thread_id = NEW.thread_id;
    IF message_role IS NULL
       OR (message_role = 'user') IS DISTINCT FROM (NEW.kind = 'user')
       OR message_role NOT IN ('user', 'assistant') THEN
        RAISE EXCEPTION 'chat memory log entry must name a user or assistant message of its thread with the matching kind'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT COALESCE(max(entry.seq) + 1, 0) INTO next_seq
      FROM public.chat_thread_memory_log AS entry
     WHERE entry.thread_id = NEW.thread_id;
    IF NEW.seq <> next_seq THEN
        RAISE EXCEPTION 'chat memory log sequence must be dense: expected %, got %', next_seq, NEW.seq
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER chat_thread_memory_log_validate_insert_trg
    BEFORE INSERT ON public.chat_thread_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_memory_log_validate_insert();

CREATE OR REPLACE FUNCTION public.chat_thread_memory_nodes_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    thread_company UUID;
    oldest TIMESTAMPTZ;
    child_count INTEGER;
BEGIN
    SELECT thread.company_id INTO thread_company
      FROM public.chat_threads AS thread
     WHERE thread.id = NEW.thread_id;
    IF thread_company IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION 'chat memory thread must belong to the memory company'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.level = 0 THEN
        SELECT message.created_at INTO oldest
          FROM public.chat_thread_memory_log AS entry
          JOIN public.chat_thread_messages AS message ON message.id = entry.message_id
         WHERE entry.thread_id = NEW.thread_id AND entry.seq = NEW.idx;
        IF oldest IS NULL THEN
            RAISE EXCEPTION 'chat memory leaf must summarize a logged message'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT count(*), min(child.source_oldest_at) INTO child_count, oldest
          FROM public.chat_thread_memory_nodes AS child
         WHERE child.thread_id = NEW.thread_id
           AND child.level = NEW.level - 1
           AND child.idx IN (NEW.idx * 2, NEW.idx * 2 + 1);
        IF child_count <> 2 THEN
            RAISE EXCEPTION 'chat memory merge requires both child summaries'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    NEW.source_oldest_at := oldest;
    RETURN NEW;
END
$$;

CREATE TRIGGER chat_thread_memory_nodes_validate_insert_trg
    BEFORE INSERT ON public.chat_thread_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_memory_nodes_validate_insert();

-- Insert-only; rows go only when their thread or company is erased (the
-- cascade is exempt by trigger depth, the 20260730090000 idiom).
CREATE OR REPLACE FUNCTION public.chat_thread_memory_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.chat_threads WHERE id = OLD.thread_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER chat_thread_memory_log_append_only
    BEFORE UPDATE OR DELETE ON public.chat_thread_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_memory_forbid_mutation();
CREATE TRIGGER chat_thread_memory_nodes_append_only
    BEFORE UPDATE OR DELETE ON public.chat_thread_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_memory_forbid_mutation();

ALTER TABLE public.chat_thread_memory_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.chat_thread_memory_log FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.chat_thread_memory_log
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.chat_thread_memory_nodes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.chat_thread_memory_nodes FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.chat_thread_memory_nodes
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.chat_thread_memory_log FROM PUBLIC;
REVOKE ALL ON public.chat_thread_memory_nodes FROM PUBLIC;
GRANT SELECT, INSERT ON public.chat_thread_memory_log TO hsm_company_runtime;
GRANT SELECT, INSERT ON public.chat_thread_memory_nodes TO hsm_company_runtime;

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('chat_thread_memory_log', '20261007210000'),
       ('chat_thread_memory_nodes', '20261007210000');

CREATE TRIGGER company_journal_enqueue_chat_memory_log
    AFTER INSERT ON public.chat_thread_memory_log
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();
CREATE TRIGGER company_journal_enqueue_chat_memory_nodes
    AFTER INSERT ON public.chat_thread_memory_nodes
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

COMMENT ON TABLE public.chat_thread_memory_log IS
    'Dense 0-based sequence over a thread''s user/assistant messages for the OptChat summary tree. Derived from chat_thread_messages, which stays authoritative.';
COMMENT ON TABLE public.chat_thread_memory_nodes IS
    'Append-only OptChat summaries: node (level, idx) covers memory-log messages [idx*2^level, (idx+1)*2^level). Hidden by readers once source_oldest_at is past company_retention_cutoff.';
