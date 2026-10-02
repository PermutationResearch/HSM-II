-- The AgentChat transcript is the conversation's authority.
--
-- An AgentChat conversation leaves rows in several places: agent_chat_inputs
-- (the input queue), agent_runs (one run per turn), run_execution_events (the
-- turn's execution trace) and chat_thread_messages (what was said). Only
-- chat_thread_messages is the conversation; the others are a queue, run
-- bookkeeping and a trace that reference it. It was append-only by habit
-- (nothing in src updates or deletes a message) but not by rule, and it was not
-- tamper evident. This migration makes it both:
--
--   * UPDATE is refused; DELETE is refused except when a thread or company is
--     erased (the cascade is exempt by trigger depth, the 20260730090000 idiom).
--   * Every message is journaled into its company's hash chain
--     (20261001060000). The table has no company_id column, so the enqueue
--     resolves the company through chat_threads.

CREATE OR REPLACE FUNCTION public.chat_thread_messages_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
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
    RAISE EXCEPTION 'chat_thread_messages is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER chat_thread_messages_append_only
    BEFORE UPDATE OR DELETE ON public.chat_thread_messages
    FOR EACH ROW EXECUTE FUNCTION public.chat_thread_messages_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_journal_enqueue_chat_message()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_company_id UUID;
    v_entry JSONB := to_jsonb(NEW);
    v_keys TEXT[];
BEGIN
    SELECT thread.company_id INTO v_company_id
      FROM public.chat_threads AS thread
     WHERE thread.id = NEW.thread_id;
    IF v_company_id IS NULL THEN
        RETURN NULL;
    END IF;
    SELECT array_agg(key ORDER BY key) INTO v_keys FROM jsonb_object_keys(v_entry) AS key;
    INSERT INTO public.company_journal_pending(
        company_id, source_table, source_id, entry_keys, entry_digest
    ) VALUES (
        v_company_id, TG_TABLE_NAME, NEW.id, v_keys,
        public.company_journal_digest(v_entry, v_keys)
    );
    RETURN NULL;
END
$$;

CREATE TRIGGER company_journal_enqueue
    AFTER INSERT ON public.chat_thread_messages
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue_chat_message();

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('chat_thread_messages', '20261001070000');

-- Re-digest a journaled row; chat messages are scoped to their company
-- through their thread.
CREATE OR REPLACE FUNCTION public.company_journal_source_digest(
    p_company_id UUID,
    p_source_table TEXT,
    p_source_id UUID,
    p_keys TEXT[]
) RETURNS TEXT
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_entry JSONB;
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.company_journal_tables AS journaled
         WHERE journaled.table_name = p_source_table
    ) THEN
        RAISE EXCEPTION 'table % is not journaled', p_source_table
            USING ERRCODE = 'invalid_parameter_value';
    END IF;
    IF p_source_table = 'chat_thread_messages' THEN
        SELECT to_jsonb(message) INTO v_entry
          FROM public.chat_thread_messages AS message
          JOIN public.chat_threads AS thread ON thread.id = message.thread_id
         WHERE message.id = p_source_id AND thread.company_id = p_company_id;
    ELSE
        EXECUTE format(
            'SELECT to_jsonb(source) FROM public.%I AS source WHERE source.id = $1 AND source.company_id = $2',
            p_source_table)
           INTO v_entry
          USING p_source_id, p_company_id;
    END IF;
    IF v_entry IS NULL THEN
        RETURN NULL;
    END IF;
    RETURN public.company_journal_digest(v_entry, p_keys);
END
$$;

COMMENT ON TABLE public.chat_thread_messages IS
    'The authoritative AgentChat transcript: append-only and journaled. agent_chat_inputs is the input queue, agent_runs the per-turn run, run_execution_events the turn trace; they reference this conversation and do not restate it.';
