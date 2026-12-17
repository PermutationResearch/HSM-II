-- Versioned, tenant-bound lazy community summaries for global memory retrieval.

CREATE TABLE memory_community_summaries (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    community_id    TEXT NOT NULL,
    policy_version  TEXT NOT NULL,
    graph_version   TEXT NOT NULL,
    source_version  TEXT NOT NULL,
    summary_text    TEXT NOT NULL,
    member_ids      UUID[] NOT NULL,
    citations       JSONB NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT memory_community_summaries_company_id_id_key UNIQUE (company_id, id),
    CONSTRAINT memory_community_summaries_version_key
        UNIQUE (company_id, community_id, policy_version, graph_version, source_version),
    CONSTRAINT memory_community_summaries_text_chk
        CHECK (char_length(summary_text) BETWEEN 1 AND 100000),
    CONSTRAINT memory_community_summaries_members_chk
        CHECK (cardinality(member_ids) BETWEEN 1 AND 1000 AND array_position(member_ids, NULL) IS NULL),
    CONSTRAINT memory_community_summaries_citations_chk
        CHECK (jsonb_typeof(citations) = 'array' AND jsonb_array_length(citations) = cardinality(member_ids))
);

CREATE INDEX idx_memory_community_summaries_search
    ON memory_community_summaries
    USING GIN (to_tsvector('english', summary_text));

CREATE INDEX idx_memory_community_summaries_company_created
    ON memory_community_summaries(company_id, created_at DESC);

-- The UUID array cannot carry a composite foreign key. Enforce the equivalent
-- company boundary here because retrieval trusts persisted member_ids when a
-- current summary is reused. Validate through the retention-filtered runtime
-- view: hidden history is not eligible for a new summary. Citation IDs must
-- cover that same set exactly.
CREATE OR REPLACE FUNCTION public.memory_community_summaries_validate_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    valid_member_count INTEGER;
    distinct_citation_count INTEGER;
BEGIN
    SELECT count(DISTINCT memory.id)::integer
      INTO valid_member_count
      FROM public.company_memory_entries AS memory
     WHERE memory.company_id = NEW.company_id
       AND memory.id = ANY(NEW.member_ids);

    IF valid_member_count IS DISTINCT FROM cardinality(NEW.member_ids) THEN
        RAISE EXCEPTION 'memory_community_summaries member_ids must be unique and belong to company %',
            NEW.company_id USING ERRCODE = 'check_violation';
    END IF;

    IF jsonb_typeof(NEW.citations) IS DISTINCT FROM 'array' THEN
        RAISE EXCEPTION 'memory_community_summaries citations must be an array'
            USING ERRCODE = 'check_violation';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM jsonb_array_elements(NEW.citations) AS citation(value)
         WHERE jsonb_typeof(citation.value) IS DISTINCT FROM 'object'
            OR NULLIF(btrim(citation.value->>'memory_id'), '') IS NULL
            OR NULLIF(btrim(citation.value->>'source_version'), '') IS NULL
    ) THEN
        RAISE EXCEPTION 'memory_community_summaries citations must contain memory_id and source_version'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT count(DISTINCT lower(citation.value->>'memory_id'))::integer
      INTO distinct_citation_count
      FROM jsonb_array_elements(NEW.citations) AS citation(value);
    IF distinct_citation_count IS DISTINCT FROM cardinality(NEW.member_ids) OR EXISTS (
        SELECT 1
          FROM jsonb_array_elements(NEW.citations) AS citation(value)
         WHERE NOT EXISTS (
             SELECT 1
               FROM unnest(NEW.member_ids) AS member(member_id)
              WHERE lower(member.member_id::text) = lower(citation.value->>'memory_id')
         )
    ) THEN
        RAISE EXCEPTION 'memory_community_summaries citations must cover every member exactly once'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.memory_community_summaries_validate_insert() FROM PUBLIC;

CREATE TRIGGER memory_community_summaries_validate_insert_trg
    BEFORE INSERT ON memory_community_summaries
    FOR EACH ROW EXECUTE FUNCTION public.memory_community_summaries_validate_insert();

CREATE OR REPLACE FUNCTION public.memory_community_summaries_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'memory_community_summaries is versioned append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.memory_community_summaries_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER memory_community_summaries_append_only_trg
    BEFORE UPDATE OR DELETE ON memory_community_summaries
    FOR EACH ROW EXECUTE FUNCTION public.memory_community_summaries_forbid_mutation();

GRANT SELECT, INSERT ON memory_community_summaries TO hsm_company_runtime;
