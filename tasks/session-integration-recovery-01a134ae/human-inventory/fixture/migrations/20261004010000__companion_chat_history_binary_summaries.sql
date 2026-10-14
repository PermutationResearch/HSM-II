-- Company-scoped, human/persona companion threads with immutable ordered turns.
-- The raw chat transcript remains chat_thread_messages; summary nodes are a
-- derived, append-only binary forest over completed turn ranges.

ALTER TABLE public.chat_threads
    ADD COLUMN companion_key TEXT,
    ADD COLUMN companion_user_id UUID,
    ADD COLUMN next_turn_seq BIGINT NOT NULL DEFAULT 0,
    ADD CONSTRAINT chat_threads_companion_key_chk
        CHECK (companion_key IS NULL OR companion_key ~ '^agent:[0-9a-f-]{36}$'),
    ADD CONSTRAINT chat_threads_companion_owner_chk
        CHECK (companion_key IS NULL OR companion_user_id IS NOT NULL),
    ADD CONSTRAINT chat_threads_next_turn_seq_chk CHECK (next_turn_seq >= 0);

CREATE UNIQUE INDEX chat_threads_companion_identity_uq
    ON public.chat_threads(company_id, companion_user_id, companion_key)
    WHERE companion_user_id IS NOT NULL AND companion_key IS NOT NULL;

ALTER TABLE public.chat_thread_messages
    ADD COLUMN turn_id UUID,
    ADD COLUMN turn_seq BIGINT,
    ADD COLUMN idempotency_key TEXT,
    ADD CONSTRAINT chat_thread_messages_turn_shape_chk
        CHECK (
            (turn_id IS NULL AND turn_seq IS NULL AND idempotency_key IS NULL)
            OR
            (turn_id IS NOT NULL AND turn_seq > 0
                AND idempotency_key IS NOT NULL
                AND btrim(idempotency_key) <> ''
                AND char_length(idempotency_key) <= 200)
        );

CREATE UNIQUE INDEX chat_thread_messages_turn_role_uq
    ON public.chat_thread_messages(thread_id, turn_id, role)
    WHERE turn_id IS NOT NULL AND role IN ('user', 'assistant');
CREATE UNIQUE INDEX chat_thread_messages_idempotency_uq
    ON public.chat_thread_messages(thread_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE INDEX chat_thread_messages_turn_order_idx
    ON public.chat_thread_messages(thread_id, turn_seq, created_at, id)
    WHERE turn_seq IS NOT NULL;
CREATE INDEX chat_thread_messages_history_search_idx
    ON public.chat_thread_messages USING GIN (to_tsvector('simple', content));

CREATE TABLE public.chat_thread_summary_nodes (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id          UUID NOT NULL REFERENCES public.chat_threads(id) ON DELETE CASCADE,
    level              SMALLINT NOT NULL,
    start_turn_seq     BIGINT NOT NULL,
    end_turn_seq       BIGINT NOT NULL,
    left_child_id      UUID REFERENCES public.chat_thread_summary_nodes(id),
    right_child_id     UUID REFERENCES public.chat_thread_summary_nodes(id),
    source_digest      TEXT NOT NULL,
    summary_text       TEXT NOT NULL,
    algorithm_version  TEXT NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT chat_thread_summary_nodes_level_chk
        CHECK (level BETWEEN 1 AND 32),
    CONSTRAINT chat_thread_summary_nodes_span_chk
        CHECK (
            start_turn_seq > 0
            AND end_turn_seq >= start_turn_seq
            AND end_turn_seq - start_turn_seq + 1 = (1::BIGINT << level)
            AND mod(start_turn_seq - 1, (1::BIGINT << level)) = 0
        ),
    CONSTRAINT chat_thread_summary_nodes_children_chk
        CHECK (
            (level = 1 AND left_child_id IS NULL AND right_child_id IS NULL)
            OR
            (level > 1 AND left_child_id IS NOT NULL AND right_child_id IS NOT NULL)
        ),
    CONSTRAINT chat_thread_summary_nodes_digest_chk
        CHECK (source_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT chat_thread_summary_nodes_text_chk
        CHECK (char_length(summary_text) BETWEEN 1 AND 4000),
    CONSTRAINT chat_thread_summary_nodes_algorithm_chk
        CHECK (algorithm_version = 'extractive-pairwise-v1'),
    CONSTRAINT chat_thread_summary_nodes_company_thread_uq
        UNIQUE (company_id, thread_id, id),
    CONSTRAINT chat_thread_summary_nodes_version_uq
        UNIQUE (company_id, thread_id, level, start_turn_seq, end_turn_seq,
                algorithm_version, source_digest)
);

CREATE INDEX chat_thread_summary_nodes_cover_idx
    ON public.chat_thread_summary_nodes(company_id, thread_id, start_turn_seq, end_turn_seq, level DESC);
CREATE INDEX chat_thread_summary_nodes_end_cover_idx
    ON public.chat_thread_summary_nodes(company_id, thread_id, end_turn_seq, level DESC, start_turn_seq);

CREATE OR REPLACE FUNCTION public.chat_thread_summary_nodes_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    thread_company UUID;
    left_node public.chat_thread_summary_nodes%ROWTYPE;
    right_node public.chat_thread_summary_nodes%ROWTYPE;
    complete_turn_count BIGINT;
BEGIN
    SELECT thread.company_id INTO thread_company
      FROM public.chat_threads AS thread
     WHERE thread.id = NEW.thread_id;
    IF thread_company IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION 'chat summary thread must belong to the summary company'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.level = 1 THEN
        SELECT count(*)
          INTO complete_turn_count
          FROM (
              SELECT message.turn_seq
                FROM public.chat_thread_messages AS message
               WHERE message.thread_id = NEW.thread_id
                 AND message.turn_seq BETWEEN NEW.start_turn_seq AND NEW.end_turn_seq
                 AND message.role IN ('user', 'assistant')
               GROUP BY message.turn_seq
              HAVING count(DISTINCT message.role) = 2
          ) AS completed_turns;
        IF COALESCE(complete_turn_count, 0) <> 2 THEN
            RAISE EXCEPTION 'level-1 summary requires two complete source turns'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT * INTO left_node
          FROM public.chat_thread_summary_nodes
         WHERE id = NEW.left_child_id;
        SELECT * INTO right_node
          FROM public.chat_thread_summary_nodes
         WHERE id = NEW.right_child_id;
        IF left_node.id IS NULL OR right_node.id IS NULL
           OR left_node.company_id <> NEW.company_id
           OR right_node.company_id <> NEW.company_id
           OR left_node.thread_id <> NEW.thread_id
           OR right_node.thread_id <> NEW.thread_id
           OR left_node.level <> NEW.level - 1
           OR right_node.level <> NEW.level - 1
           OR left_node.start_turn_seq <> NEW.start_turn_seq
           OR left_node.end_turn_seq + 1 <> right_node.start_turn_seq
           OR right_node.end_turn_seq <> NEW.end_turn_seq THEN
            RAISE EXCEPTION 'chat summary children must be adjacent matching ranges'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER chat_thread_summary_nodes_validate_insert_trg
    BEFORE INSERT ON public.chat_thread_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_summary_nodes_validate_insert();

CREATE OR REPLACE FUNCTION public.chat_thread_summary_nodes_forbid_mutation()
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
    RAISE EXCEPTION 'chat_thread_summary_nodes is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER chat_thread_summary_nodes_append_only
    BEFORE UPDATE OR DELETE ON public.chat_thread_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_summary_nodes_forbid_mutation();

ALTER TABLE public.chat_thread_summary_nodes ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.chat_thread_summary_nodes
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.chat_thread_summary_nodes FROM PUBLIC;
GRANT SELECT, INSERT ON public.chat_thread_summary_nodes TO hsm_company_runtime;

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('chat_thread_summary_nodes', '20261004010000');

CREATE TRIGGER company_journal_enqueue_chat_summary
    AFTER INSERT ON public.chat_thread_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

COMMENT ON COLUMN public.chat_threads.companion_key IS
    'Stable company-agent identity for a human-owned companion conversation; NULL marks legacy non-companion threads.';
COMMENT ON COLUMN public.chat_threads.companion_user_id IS
    'Stable internal_user_id from user_identities; kept separate from canonical_user_id, which references a user_identities row id.';
COMMENT ON TABLE public.chat_thread_summary_nodes IS
    'Append-only extractive summaries over aligned binary ranges of completed companion turns. Raw chat_thread_messages remain authoritative.';
