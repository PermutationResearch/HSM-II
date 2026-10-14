-- Derived vectors are usable only for the source and embedding space that
-- produced them. Existing vectors have no proven identity and remain cold.
ALTER TABLE public.company_memory_entries_stored
    ADD COLUMN embedding_space TEXT,
    ADD COLUMN embedding_surface TEXT,
    ADD COLUMN embedding_source_digest TEXT;
ALTER TABLE public.memory_chunks
    ADD COLUMN embedding_space TEXT,
    ADD COLUMN embedding_surface TEXT,
    ADD COLUMN embedding_source_digest TEXT;

CREATE FUNCTION public.company_memory_entry_embedding_digest(
    p_title TEXT, p_body TEXT, p_l0 TEXT, p_l1 TEXT
) RETURNS TEXT LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT encode(digest(convert_to(
        jsonb_build_array(p_title, p_body, p_l0, p_l1)::text, 'UTF8'
    ), 'sha256'), 'hex')
$$;
CREATE FUNCTION public.company_memory_chunk_embedding_digest(
    p_text TEXT, p_l0 TEXT, p_l1 TEXT
) RETURNS TEXT LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT encode(digest(convert_to(
        jsonb_build_array(p_text, p_l0, p_l1)::text, 'UTF8'
    ), 'sha256'), 'hex')
$$;

-- The retained-memory view is auto-updatable; appended columns must be
-- projected explicitly by replacing it after changing the base table.
CREATE OR REPLACE VIEW public.company_memory_entries AS
    SELECT m.* FROM public.company_memory_entries_stored m
    WHERE COALESCE(
        m.created_at > public.company_retention_cutoff(m.company_id, 'memory'), TRUE
    );

-- Verified content stays immutable while the new derived-vector identity is
-- allowed to change together with its embedding bytes.
CREATE OR REPLACE FUNCTION public.memory_verified_content_immutable() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF EXISTS(SELECT 1 FROM memory_revs WHERE company_id=OLD.company_id AND memory_id=OLD.id)
       AND (to_jsonb(NEW) - ARRAY['embedding_json','embedding_vec','embedding_space',
           'embedding_surface','embedding_source_digest','updated_at','is_latest','supersedes_memory_id'])
           IS DISTINCT FROM
           (to_jsonb(OLD) - ARRAY['embedding_json','embedding_vec','embedding_space',
           'embedding_surface','embedding_source_digest','updated_at','is_latest','supersedes_memory_id']) THEN
        RAISE EXCEPTION 'verified memory content is immutable; append and review a successor revision';
    END IF;
    RETURN NEW;
END $$;
