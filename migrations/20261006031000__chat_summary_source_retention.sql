-- Retention for companion summaries keys on the age of the SOURCE turns a node
-- covers, not on when the node was written.
--
-- A summary node written today over turns that expire tomorrow kept exposing
-- their extracted text for the node's whole retention lifetime, because reads
-- compared chat_thread_summary_nodes.created_at with the retention cutoff.
-- source_oldest_at is the oldest source message under the node's range; the
-- insert trigger derives it (level 1 from the source messages, higher levels as
-- the LEAST of the two children), so callers cannot misstate it.

ALTER TABLE public.chat_thread_summary_nodes
    ADD COLUMN source_oldest_at TIMESTAMPTZ;

-- Backfill existing rows. The table is append-only; the guard is lifted only for
-- this one derived-column fill inside the migration transaction.
ALTER TABLE public.chat_thread_summary_nodes
    DISABLE TRIGGER chat_thread_summary_nodes_append_only;

UPDATE public.chat_thread_summary_nodes AS node
   SET source_oldest_at = COALESCE(
           (SELECT min(message.created_at)
              FROM public.chat_thread_messages AS message
             WHERE message.thread_id = node.thread_id
               AND message.turn_seq BETWEEN node.start_turn_seq AND node.end_turn_seq
               AND message.role IN ('user', 'assistant')),
           -- Sources that no longer exist were reclaimed; never resurface them.
           '-infinity'::timestamptz
       );

ALTER TABLE public.chat_thread_summary_nodes
    ENABLE TRIGGER chat_thread_summary_nodes_append_only;

ALTER TABLE public.chat_thread_summary_nodes
    ALTER COLUMN source_oldest_at SET NOT NULL;

CREATE INDEX chat_thread_summary_nodes_source_age_idx
    ON public.chat_thread_summary_nodes(company_id, source_oldest_at);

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
    oldest_source TIMESTAMPTZ;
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
        SELECT min(message.created_at)
          INTO oldest_source
          FROM public.chat_thread_messages AS message
         WHERE message.thread_id = NEW.thread_id
           AND message.turn_seq BETWEEN NEW.start_turn_seq AND NEW.end_turn_seq
           AND message.role IN ('user', 'assistant');
        NEW.source_oldest_at := oldest_source;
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
           OR left_node.algorithm_version <> NEW.algorithm_version
           OR right_node.algorithm_version <> NEW.algorithm_version
           OR left_node.start_turn_seq <> NEW.start_turn_seq
           OR left_node.end_turn_seq + 1 <> right_node.start_turn_seq
           OR right_node.end_turn_seq <> NEW.end_turn_seq THEN
            RAISE EXCEPTION 'chat summary children must be adjacent matching ranges'
                USING ERRCODE = 'check_violation';
        END IF;
        NEW.source_oldest_at := LEAST(left_node.source_oldest_at, right_node.source_oldest_at);
    END IF;
    RETURN NEW;
END
$$;

COMMENT ON COLUMN public.chat_thread_summary_nodes.source_oldest_at IS
    'Oldest source message under this node''s turn range, derived by the insert trigger. Retention hides a node once this falls behind the company messages cutoff.';
