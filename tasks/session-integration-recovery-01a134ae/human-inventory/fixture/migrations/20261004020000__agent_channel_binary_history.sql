-- Immutable pairwise history summaries over the existing append-only room log.
-- Raw agent_channel_messages remain authoritative; summaries only bound model context.

CREATE TABLE public.agent_channel_summary_nodes (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    channel_id         UUID NOT NULL,
    level              SMALLINT NOT NULL,
    start_sequence     BIGINT NOT NULL,
    end_sequence       BIGINT NOT NULL,
    source_oldest_at   TIMESTAMPTZ NOT NULL,
    left_child_id      UUID REFERENCES public.agent_channel_summary_nodes(id),
    right_child_id     UUID REFERENCES public.agent_channel_summary_nodes(id),
    source_digest      TEXT NOT NULL,
    summary_text       TEXT NOT NULL,
    algorithm_version  TEXT NOT NULL DEFAULT 'extractive-pairwise-v1',
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT agent_channel_summary_channel_fk
        FOREIGN KEY (company_id, channel_id)
        REFERENCES public.agent_channels(company_id, id) ON DELETE CASCADE,
    CONSTRAINT agent_channel_summary_level_chk CHECK (level BETWEEN 1 AND 32),
    CONSTRAINT agent_channel_summary_span_chk CHECK (
        start_sequence >= 0
        AND end_sequence >= start_sequence
        AND end_sequence - start_sequence + 1 = (1::BIGINT << level)
        AND mod(start_sequence, (1::BIGINT << level)) = 0
    ),
    CONSTRAINT agent_channel_summary_children_chk CHECK (
        (level = 1 AND left_child_id IS NULL AND right_child_id IS NULL)
        OR (level > 1 AND left_child_id IS NOT NULL AND right_child_id IS NOT NULL)
    ),
    CONSTRAINT agent_channel_summary_digest_chk CHECK (source_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT agent_channel_summary_text_chk CHECK (char_length(summary_text) BETWEEN 1 AND 4000),
    CONSTRAINT agent_channel_summary_algorithm_chk CHECK (algorithm_version = 'extractive-pairwise-v1'),
    CONSTRAINT agent_channel_summary_company_channel_id_uq UNIQUE (company_id, channel_id, id),
    CONSTRAINT agent_channel_summary_version_uq UNIQUE (
        company_id, channel_id, level, start_sequence, end_sequence, algorithm_version, source_digest
    )
);

CREATE INDEX agent_channel_summary_cover_idx
    ON public.agent_channel_summary_nodes(company_id, channel_id, start_sequence, end_sequence, level DESC);
CREATE INDEX agent_channel_summary_end_cover_idx
    ON public.agent_channel_summary_nodes(company_id, channel_id, end_sequence, level DESC, start_sequence);
CREATE INDEX agent_channel_messages_history_search_idx
    ON public.agent_channel_messages_stored USING GIN (to_tsvector('simple', body));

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

CREATE TRIGGER agent_channel_summary_validate_insert_trg
    BEFORE INSERT ON public.agent_channel_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.agent_channel_summary_validate_insert();

CREATE OR REPLACE FUNCTION public.agent_channel_summary_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.agent_channels WHERE id = OLD.channel_id AND company_id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'agent_channel_summary_nodes is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER agent_channel_summary_append_only
    BEFORE UPDATE OR DELETE ON public.agent_channel_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.agent_channel_summary_forbid_mutation();

ALTER TABLE public.agent_channel_summary_nodes ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.agent_channel_summary_nodes
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.agent_channel_summary_nodes FROM PUBLIC;
GRANT SELECT, INSERT ON public.agent_channel_summary_nodes TO hsm_company_runtime;

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('agent_channel_summary_nodes', '20261004020000');

CREATE TRIGGER company_journal_enqueue_agent_channel_summary
    AFTER INSERT ON public.agent_channel_summary_nodes
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

COMMENT ON TABLE public.agent_channel_summary_nodes IS
    'Append-only extractive binary summaries over aligned room-message ranges. agent_channel_messages remain authoritative.';
