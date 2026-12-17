-- Admit the merge-pairwise-v2 summary algorithm (src/company_os/summary_tree.rs)
-- on both binary history trees.
--
-- extractive-pairwise-v1 built each parent from a byte prefix of each child, so a
-- deep node mostly carried nested range headers and first sentences of its
-- earliest turns. v2 parents merge their children's labelled segments so every
-- level represents its whole span. Existing v1 rows stay valid and immutable; the
-- runtime reads and builds only the current version, and a parent must never mix
-- versions with its children.

ALTER TABLE public.chat_thread_summary_nodes
    DROP CONSTRAINT chat_thread_summary_nodes_algorithm_chk,
    ADD CONSTRAINT chat_thread_summary_nodes_algorithm_chk
        CHECK (algorithm_version IN ('extractive-pairwise-v1', 'merge-pairwise-v2'));

ALTER TABLE public.agent_channel_summary_nodes
    DROP CONSTRAINT agent_channel_summary_algorithm_chk,
    ADD CONSTRAINT agent_channel_summary_algorithm_chk
        CHECK (algorithm_version IN ('extractive-pairwise-v1', 'merge-pairwise-v2'));

ALTER TABLE public.agent_channel_summary_nodes
    ALTER COLUMN algorithm_version SET DEFAULT 'merge-pairwise-v2';

CREATE OR REPLACE FUNCTION public.agent_channel_summary_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    left_node public.agent_channel_summary_nodes%ROWTYPE;
    right_node public.agent_channel_summary_nodes%ROWTYPE;
    source_count BIGINT;
    source_oldest TIMESTAMPTZ;
BEGIN
    IF NEW.level = 1 THEN
        SELECT count(*), min(created_at) INTO source_count, source_oldest
          FROM public.agent_channel_messages
         WHERE company_id = NEW.company_id AND channel_id = NEW.channel_id
           AND sequence BETWEEN NEW.start_sequence AND NEW.end_sequence;
        IF source_count <> 2 OR NEW.source_oldest_at IS DISTINCT FROM source_oldest THEN
            RAISE EXCEPTION 'level-1 channel summary requires two source messages'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT * INTO left_node FROM public.agent_channel_summary_nodes WHERE id = NEW.left_child_id;
        SELECT * INTO right_node FROM public.agent_channel_summary_nodes WHERE id = NEW.right_child_id;
        IF left_node.id IS NULL OR right_node.id IS NULL
           OR left_node.company_id <> NEW.company_id OR right_node.company_id <> NEW.company_id
           OR left_node.channel_id <> NEW.channel_id OR right_node.channel_id <> NEW.channel_id
           OR left_node.level <> NEW.level - 1 OR right_node.level <> NEW.level - 1
           OR left_node.algorithm_version <> NEW.algorithm_version
           OR right_node.algorithm_version <> NEW.algorithm_version
           OR left_node.start_sequence <> NEW.start_sequence
           OR left_node.end_sequence + 1 <> right_node.start_sequence
           OR right_node.end_sequence <> NEW.end_sequence
           OR NEW.source_oldest_at IS DISTINCT FROM LEAST(
                left_node.source_oldest_at, right_node.source_oldest_at
           ) THEN
            RAISE EXCEPTION 'channel summary children must be adjacent matching ranges'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN NEW;
END
$$;

COMMENT ON TABLE public.agent_channel_summary_nodes IS
    'Append-only pairwise binary summaries over aligned room-message ranges (merge-pairwise-v2 merges child segments so each node covers its whole span). agent_channel_messages remain authoritative.';
