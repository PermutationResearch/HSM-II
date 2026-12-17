-- Reviewed Markdown bytes are retained with their approval lineage. PostgreSQL
-- commits the revision atomically; workspace files and vectors are projections.
-- This migration never asserts that a filesystem publication took place.
CREATE TABLE public.company_handbook_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    generation BIGINT NOT NULL CHECK(generation > 0),
    revision_key UUID NOT NULL CHECK(revision_key <> '00000000-0000-0000-0000-000000000000'),
    kind TEXT NOT NULL CHECK(kind IN ('baseline','approved_change')),
    previous_revision_id UUID,
    source_proposal_id UUID NOT NULL,
    decision_id UUID,
    snapshot_json TEXT NOT NULL CHECK(octet_length(snapshot_json) BETWEEN 1 AND 4194304),
    snapshot_digest TEXT NOT NULL CHECK(snapshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    document_digest TEXT NOT NULL CHECK(document_digest ~ '^sha256:[0-9a-f]{64}$'),
    principal_token_id UUID NOT NULL,
    activated_by TEXT NOT NULL CHECK(octet_length(activated_by) BETWEEN 1 AND 256),
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,generation),
    UNIQUE(company_id,revision_key),
    UNIQUE(company_id,decision_id),
    FOREIGN KEY(company_id,previous_revision_id)
        REFERENCES public.company_handbook_revisions(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,source_proposal_id)
        REFERENCES public.company_handbook_proposals(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,decision_id)
        REFERENCES public.company_handbook_decisions(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,principal_token_id)
        REFERENCES public.company_review_human_authorities(company_id,principal_token_id) ON DELETE RESTRICT,
    CHECK((kind='baseline' AND generation=1 AND previous_revision_id IS NULL AND decision_id IS NULL)
       OR (kind='approved_change' AND generation>1 AND previous_revision_id IS NOT NULL AND decision_id IS NOT NULL))
);
ALTER TABLE public.company_handbook_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_handbook_revisions FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_handbook_revisions
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
CREATE TRIGGER handbook_revision_direct_dml BEFORE INSERT ON public.company_handbook_revisions
    FOR EACH ROW EXECUTE FUNCTION public.company_review_direct_dml_guard();
CREATE TRIGGER handbook_revision_immutable BEFORE UPDATE OR DELETE ON public.company_handbook_revisions
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_immutable_guard();

-- Emergency revocation is a separate append-only fact. It never erases or
-- rewrites the exact handbook bytes a historical run retained.
CREATE TABLE public.company_handbook_revision_revocations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    revision_id UUID NOT NULL,
    revocation_key UUID NOT NULL CHECK(revocation_key <> '00000000-0000-0000-0000-000000000000'),
    principal_token_id UUID NOT NULL,
    revoked_by TEXT NOT NULL CHECK(octet_length(revoked_by) BETWEEN 1 AND 256),
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,revision_id),
    UNIQUE(company_id,revocation_key),
    FOREIGN KEY(company_id,revision_id)
        REFERENCES public.company_handbook_revisions(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,principal_token_id)
        REFERENCES public.company_review_human_authorities(company_id,principal_token_id) ON DELETE RESTRICT
);
ALTER TABLE public.company_handbook_revision_revocations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_handbook_revision_revocations FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_handbook_revision_revocations
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
CREATE TRIGGER handbook_revision_revocation_direct_dml
    BEFORE INSERT ON public.company_handbook_revision_revocations
    FOR EACH ROW EXECUTE FUNCTION public.company_review_direct_dml_guard();
CREATE TRIGGER handbook_revision_revocation_immutable
    BEFORE UPDATE OR DELETE ON public.company_handbook_revision_revocations
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_immutable_guard();

CREATE FUNCTION public.company_handbook_publish_revision(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_proposal_id UUID,p_proposal_digest TEXT,
    p_kind TEXT,p_revision_key UUID,p_expected_revision_id UUID,p_decision_id UUID,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    proposal public.company_handbook_proposals%ROWTYPE;
    current_revision public.company_handbook_revisions%ROWTYPE;
    stored public.company_handbook_revisions%ROWTYPE;
    decision public.company_handbook_decisions%ROWTYPE;
    raw TEXT;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook revision requires an exact signed tenant context';
    END IF;
    -- Serializes first-baseline and competing successor writes, including when
    -- there is no head row yet. No file I/O or embedding call holds this lock.
    PERFORM pg_advisory_xact_lock(hashtextextended('handbook:'||p_company_id::text,0));
    PERFORM 1 FROM public.company_review_human_authorities
        WHERE company_id=p_company_id AND principal_token_id=p_principal_token_id FOR UPDATE;
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_revision_key IS NULL OR p_revision_key='00000000-0000-0000-0000-000000000000'
       OR (p_kind IN ('baseline','approved_change')) IS NOT TRUE
       OR (octet_length(p_reason) BETWEEN 1 AND 4096) IS NOT TRUE
       OR btrim(p_reason,E' \t\n\r\f\013'||U&'\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000\FEFF')='' THEN
        RAISE EXCEPTION 'handbook revision requires a bounded reason, kind and replay key';
    END IF;
    SELECT * INTO proposal FROM public.company_handbook_proposals
        WHERE company_id=p_company_id AND id=p_proposal_id AND task_id=p_task_id AND run_id=p_run_id;
    IF proposal.id IS NULL OR proposal.proposal_digest IS DISTINCT FROM p_proposal_digest THEN
        RAISE EXCEPTION 'handbook revision requires the exact task/run proposal';
    END IF;
    SELECT * INTO stored FROM public.company_handbook_revisions
        WHERE company_id=p_company_id AND revision_key=p_revision_key;
    IF stored.id IS NOT NULL THEN
        IF stored.source_proposal_id IS DISTINCT FROM p_proposal_id OR stored.kind IS DISTINCT FROM p_kind
           OR stored.previous_revision_id IS DISTINCT FROM p_expected_revision_id
           OR stored.decision_id IS DISTINCT FROM p_decision_id
           OR stored.principal_token_id IS DISTINCT FROM p_principal_token_id
           OR stored.activated_by IS DISTINCT FROM p_actor OR stored.reason IS DISTINCT FROM p_reason THEN
            RAISE EXCEPTION 'handbook revision key owns a different immutable publication';
        END IF;
        -- Retrying an old publication returns its record; it never moves head.
        RETURN stored.id;
    END IF;
    SELECT * INTO current_revision FROM public.company_handbook_revisions
        WHERE company_id=p_company_id ORDER BY generation DESC LIMIT 1;
    IF p_kind='baseline' THEN
        IF current_revision.id IS NOT NULL OR p_expected_revision_id IS NOT NULL OR p_decision_id IS NOT NULL THEN
            RAISE EXCEPTION 'handbook baseline must be explicitly approved once before any successor';
        END IF;
        -- Human adoption of the exact captured baseline is a separate action
        -- from approving a proposed edit. Capture alone cannot initialize head.
        raw:=proposal.proposal_json::jsonb#>>'{base_snapshot,snapshot_json}';
    ELSE
        IF current_revision.id IS NULL OR current_revision.id IS DISTINCT FROM p_expected_revision_id
           OR current_revision.snapshot_digest IS DISTINCT FROM proposal.base_snapshot_digest
           OR current_revision.document_digest IS DISTINCT FROM proposal.base_document_digest THEN
            RAISE EXCEPTION 'handbook revision conflict: authoritative base changed or is missing';
        END IF;
        SELECT * INTO decision FROM public.company_handbook_decisions
            WHERE company_id=p_company_id AND id=p_decision_id AND proposal_id=p_proposal_id;
        IF decision.id IS NULL OR decision.decision IS DISTINCT FROM 'approved'
           OR decision.proposal_digest IS DISTINCT FROM proposal.proposal_digest
           OR decision.base_snapshot_digest IS DISTINCT FROM current_revision.snapshot_digest
           OR decision.base_document_digest IS DISTINCT FROM current_revision.document_digest
           OR decision.proposed_document_digest IS DISTINCT FROM proposal.proposed_document_digest THEN
            RAISE EXCEPTION 'handbook activation requires the exact approved decision';
        END IF;
        raw:=jsonb_set(current_revision.snapshot_json::jsonb,'{files,0}',
            (proposal.proposal_json::jsonb#>'{document,proposed}')||
            jsonb_build_object('path','BOARD_MINUTES_HANDBOOK.md'))::text;
    END IF;
    INSERT INTO public.company_handbook_revisions(company_id,generation,revision_key,kind,
        previous_revision_id,source_proposal_id,decision_id,snapshot_json,snapshot_digest,
        document_digest,principal_token_id,activated_by,reason)
    VALUES(p_company_id,COALESCE(current_revision.generation,0)+1,p_revision_key,p_kind,
        current_revision.id,p_proposal_id,p_decision_id,raw,
        'sha256:'||encode(sha256(convert_to(raw,'UTF8')),'hex'),
        raw::jsonb#>>'{files,0,digest}',p_principal_token_id,p_actor,p_reason)
    RETURNING * INTO stored;
    RETURN stored.id;
END $$;

CREATE FUNCTION public.company_handbook_revoke_revision(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_proposal_id UUID,p_revision_id UUID,
    p_revocation_key UUID,p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE revision public.company_handbook_revisions%ROWTYPE;
    stored public.company_handbook_revision_revocations%ROWTYPE;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook revocation requires an exact signed tenant context';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('handbook:'||p_company_id::text,0));
    PERFORM 1 FROM public.company_review_human_authorities
        WHERE company_id=p_company_id AND principal_token_id=p_principal_token_id FOR UPDATE;
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_revocation_key IS NULL OR p_revocation_key='00000000-0000-0000-0000-000000000000'
       OR (octet_length(p_reason) BETWEEN 1 AND 4096) IS NOT TRUE
       OR btrim(p_reason,E' \t\n\r\f\013'||U&'\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000\FEFF')='' THEN
        RAISE EXCEPTION 'handbook revocation requires a bounded reason and replay key';
    END IF;
    SELECT revision_row.* INTO revision
      FROM public.company_handbook_revisions revision_row
      JOIN public.company_handbook_proposals proposal
        ON proposal.company_id=revision_row.company_id AND proposal.id=revision_row.source_proposal_id
     WHERE revision_row.company_id=p_company_id AND revision_row.id=p_revision_id
       AND proposal.id=p_proposal_id AND proposal.task_id=p_task_id AND proposal.run_id=p_run_id;
    IF revision.id IS NULL THEN
        RAISE EXCEPTION 'handbook revocation requires the exact proposal, task and run revision';
    END IF;
    SELECT * INTO stored FROM public.company_handbook_revision_revocations
        WHERE company_id=p_company_id AND revocation_key=p_revocation_key;
    IF stored.id IS NOT NULL THEN
        IF stored.revision_id IS DISTINCT FROM p_revision_id
           OR stored.principal_token_id IS DISTINCT FROM p_principal_token_id
           OR stored.revoked_by IS DISTINCT FROM p_actor OR stored.reason IS DISTINCT FROM p_reason THEN
            RAISE EXCEPTION 'handbook revocation key owns a different immutable revocation';
        END IF;
        RETURN stored.id;
    END IF;
    IF EXISTS(SELECT 1 FROM public.company_handbook_revision_revocations
        WHERE company_id=p_company_id AND revision_id=p_revision_id) THEN
        RAISE EXCEPTION 'handbook revision is already revoked';
    END IF;
    INSERT INTO public.company_handbook_revision_revocations(company_id,revision_id,revocation_key,
        principal_token_id,revoked_by,reason)
    VALUES(p_company_id,p_revision_id,p_revocation_key,p_principal_token_id,p_actor,p_reason)
    RETURNING * INTO stored;
    RETURN stored.id;
END $$;

-- Derived vectors never carry replacement source text or an approval flag.
-- Chunk text is reconstructed from retained Markdown (2000 Unicode characters
-- per chunk, no overlap). One revision has at most 66 chunks. Exact filtered
-- pgvector search is sufficient here; choose ANN indexes from measured scale.
CREATE TABLE public.company_handbook_embeddings (
    company_id UUID NOT NULL,
    revision_id UUID NOT NULL,
    chunk_index INTEGER NOT NULL CHECK(chunk_index BETWEEN 0 AND 65),
    embedding_space TEXT NOT NULL CHECK(octet_length(embedding_space) BETWEEN 1 AND 512),
    content_digest TEXT NOT NULL CHECK(content_digest ~ '^sha256:[0-9a-f]{64}$'),
    embedding public.vector(768) NOT NULL,
    indexed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(company_id,revision_id,embedding_space,chunk_index),
    FOREIGN KEY(company_id,revision_id)
        REFERENCES public.company_handbook_revisions(company_id,id) ON DELETE RESTRICT
);
ALTER TABLE public.company_handbook_embeddings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_handbook_embeddings FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_handbook_embeddings
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
CREATE TRIGGER handbook_embedding_direct_dml BEFORE INSERT OR UPDATE OR DELETE ON public.company_handbook_embeddings
    FOR EACH ROW EXECUTE FUNCTION public.company_review_direct_dml_guard();

CREATE FUNCTION public.company_handbook_current_revision(p_company_id UUID,p_expected_revision_id UUID)
RETURNS public.company_handbook_revisions LANGUAGE plpgsql SECURITY DEFINER STABLE
SET search_path=pg_catalog,public AS $$
DECLARE revision public.company_handbook_revisions%ROWTYPE;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook read requires an exact signed tenant context';
    END IF;
    SELECT * INTO revision FROM public.company_handbook_revisions
        WHERE company_id=p_company_id ORDER BY generation DESC LIMIT 1;
    IF revision.id IS NULL OR (p_expected_revision_id IS NOT NULL AND revision.id<>p_expected_revision_id) THEN
        RAISE EXCEPTION 'handbook revision conflict: authoritative base changed or is missing';
    END IF;
    IF EXISTS(SELECT 1 FROM public.company_handbook_revision_revocations revoked
        WHERE revoked.company_id=p_company_id AND revoked.revision_id=revision.id) THEN
        RAISE EXCEPTION 'handbook revision is revoked';
    END IF;
    RETURN revision;
END $$;

-- Fresh admission is linearized with publication and requires the current
-- head. Recovery may use an immutable superseded revision, but an explicit
-- emergency revocation always stops it. The transaction retains this advisory
-- lock until its run record and execution_start evidence commit.
CREATE FUNCTION public.company_handbook_admit_revision(
    p_company_id UUID,p_revision_id UUID,p_mode TEXT)
RETURNS public.company_handbook_revisions LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE revision public.company_handbook_revisions%ROWTYPE;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook admission requires an exact signed tenant context';
    END IF;
    IF p_mode NOT IN ('fresh','recovery') THEN
        RAISE EXCEPTION 'handbook admission mode must be fresh or recovery';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('handbook:'||p_company_id::text,0));
    SELECT * INTO revision FROM public.company_handbook_revisions
        WHERE company_id=p_company_id AND id=p_revision_id;
    IF revision.id IS NULL THEN
        RAISE EXCEPTION 'handbook revision conflict: authoritative base changed or is missing';
    END IF;
    IF EXISTS(SELECT 1 FROM public.company_handbook_revision_revocations revoked
        WHERE revoked.company_id=p_company_id AND revoked.revision_id=p_revision_id) THEN
        RAISE EXCEPTION 'handbook revision is revoked';
    END IF;
    IF p_mode='fresh' THEN
        PERFORM public.company_handbook_current_revision(p_company_id,p_revision_id);
    END IF;
    RETURN revision;
END $$;

CREATE FUNCTION public.company_handbook_chunks(p_company_id UUID,p_revision_id UUID)
RETURNS TABLE(chunk_index INTEGER,start_character INTEGER,content TEXT,content_digest TEXT)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
    SELECT n, n*2000, substring(document FROM n*2000+1 FOR 2000),
        'sha256:'||encode(sha256(convert_to(substring(document FROM n*2000+1 FOR 2000),'UTF8')),'hex')
    FROM (SELECT r.snapshot_json::jsonb#>>'{files,0,text}' AS document
        FROM public.company_handbook_revisions r WHERE r.company_id=p_company_id
        AND r.id=p_revision_id AND r.company_id=public.app_current_company_id()) source
    CROSS JOIN LATERAL generate_series(0,(char_length(document)-1)/2000) n
    WHERE document<>'';
$$;

CREATE FUNCTION public.company_handbook_index_chunk(
    p_company_id UUID,p_revision_id UUID,p_chunk_index INTEGER,p_content_digest TEXT,
    p_embedding_space TEXT,p_embedding TEXT,p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT)
RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE chunk RECORD; vec public.vector(768);
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook index requires an exact signed tenant context';
    END IF;
    IF NOT EXISTS(SELECT 1 FROM public.company_authenticate_principal_token(p_company_id,
        encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'),FALSE) auth
        WHERE auth.token_id=p_principal_token_id AND auth.principal=p_actor) THEN
        RAISE EXCEPTION 'handbook index requires a valid bound principal bearer';
    END IF;
    IF (octet_length(p_embedding_space) BETWEEN 1 AND 512) IS NOT TRUE OR btrim(p_embedding_space)='' THEN
        RAISE EXCEPTION 'handbook embedding space is required';
    END IF;
    -- A late index completion cannot make a superseded revision current.
    PERFORM pg_advisory_xact_lock(hashtextextended('handbook:'||p_company_id::text,0));
    PERFORM public.company_handbook_current_revision(p_company_id,p_revision_id);
    SELECT * INTO chunk FROM public.company_handbook_chunks(p_company_id,p_revision_id)
        WHERE chunk_index=p_chunk_index;
    IF chunk.content_digest IS NULL OR chunk.content_digest IS DISTINCT FROM p_content_digest THEN
        RAISE EXCEPTION 'handbook embedding must identify an exact retained chunk';
    END IF;
    vec:=p_embedding::public.vector(768);
    IF vec IS NULL OR public.vector_norm(vec)<=0 THEN
        RAISE EXCEPTION 'handbook embedding must be a nonzero finite 768-dimensional vector';
    END IF;
    INSERT INTO public.company_handbook_embeddings(company_id,revision_id,chunk_index,
        embedding_space,content_digest,embedding)
    VALUES(p_company_id,p_revision_id,p_chunk_index,p_embedding_space,p_content_digest,vec)
    ON CONFLICT(company_id,revision_id,embedding_space,chunk_index) DO UPDATE
        SET embedding=EXCLUDED.embedding,content_digest=EXCLUDED.content_digest,indexed_at=clock_timestamp();
END $$;

CREATE FUNCTION public.company_handbook_search(
    p_company_id UUID,p_revision_id UUID,p_query TEXT,p_embedding_space TEXT,p_query_embedding TEXT)
RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER STABLE
SET search_path=pg_catalog,public AS $$
DECLARE revision public.company_handbook_revisions%ROWTYPE; result JSONB; vec public.vector(768);
BEGIN
    revision:=public.company_handbook_current_revision(p_company_id,p_revision_id);
    IF (octet_length(p_query) BETWEEN 1 AND 4096) IS NOT TRUE OR btrim(p_query)='' THEN
        RAISE EXCEPTION 'bounded handbook search query is required';
    END IF;
    IF p_query_embedding IS NOT NULL THEN
        vec:=p_query_embedding::public.vector(768);
        IF public.vector_norm(vec)<=0 OR (octet_length(p_embedding_space) BETWEEN 1 AND 512) IS NOT TRUE
           OR btrim(p_embedding_space)='' THEN
            RAISE EXCEPTION 'nonzero handbook query vector and embedding space are required';
        END IF;
    END IF;
    WITH chunks AS MATERIALIZED (
        SELECT c.*,to_tsvector('simple',c.content) AS terms,e.embedding
        FROM public.company_handbook_chunks(p_company_id,revision.id) c
        LEFT JOIN public.company_handbook_embeddings e ON e.company_id=p_company_id
            AND e.revision_id=revision.id AND e.chunk_index=c.chunk_index
            AND e.embedding_space=p_embedding_space AND e.content_digest=c.content_digest
    ), lexical AS (
        SELECT chunk_index,row_number() OVER(ORDER BY ts_rank_cd(terms,websearch_to_tsquery('simple',p_query)) DESC,chunk_index) AS rank
        FROM chunks WHERE terms @@ websearch_to_tsquery('simple',p_query)
    ), dense AS (
        SELECT chunk_index,row_number() OVER(ORDER BY embedding <=> vec,chunk_index) AS rank
        FROM chunks WHERE vec IS NOT NULL AND embedding IS NOT NULL
    ), ranked AS (
        SELECT c.chunk_index,c.start_character,c.content,c.content_digest,
            COALESCE(1.0/(60+l.rank),0)+COALESCE(1.0/(60+d.rank),0) AS score
        FROM chunks c LEFT JOIN lexical l USING(chunk_index) LEFT JOIN dense d USING(chunk_index)
        WHERE l.rank IS NOT NULL OR d.rank IS NOT NULL
        ORDER BY score DESC,c.chunk_index LIMIT 8
    ) SELECT jsonb_build_object(
        'schema','hsm.company_os.handbook_search.v1','revision_id',revision.id,
        'snapshot_digest',revision.snapshot_digest,'document_digest',revision.document_digest,
        'source_proposal_id',revision.source_proposal_id,'decision_id',revision.decision_id,
        'embedding_space',p_embedding_space,'total_chunks',(SELECT count(*) FROM chunks),
        'indexed_chunks',(SELECT count(*) FROM chunks WHERE embedding IS NOT NULL),
        'semantic_status',CASE WHEN vec IS NULL THEN 'not_requested'
            WHEN (SELECT count(*) FROM chunks WHERE embedding IS NULL)=0 THEN 'ready'
            WHEN (SELECT count(*) FROM chunks WHERE embedding IS NOT NULL)=0 THEN 'pending' ELSE 'partial' END,
        'matches',COALESCE((SELECT jsonb_agg(to_jsonb(ranked) ORDER BY score DESC,chunk_index) FROM ranked),'[]'::jsonb))
    INTO result;
    RETURN result;
END $$;

ALTER TABLE public.company_handbook_revisions OWNER TO hsm_review_ledger_owner;
ALTER TABLE public.company_handbook_revision_revocations OWNER TO hsm_review_ledger_owner;
ALTER TABLE public.company_handbook_embeddings OWNER TO hsm_review_ledger_owner;
REVOKE ALL ON public.company_handbook_revisions,public.company_handbook_revision_revocations,
    public.company_handbook_embeddings FROM PUBLIC,hsm_company_runtime;
GRANT SELECT ON public.company_handbook_revisions,public.company_handbook_revision_revocations,
    public.company_handbook_embeddings TO hsm_company_runtime;
ALTER FUNCTION public.company_handbook_publish_revision(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_revoke_revision(UUID,UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_current_revision(UUID,UUID) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_admit_revision(UUID,UUID,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_chunks(UUID,UUID) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_index_chunk(UUID,UUID,INTEGER,TEXT,TEXT,TEXT,UUID,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_search(UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
REVOKE ALL ON FUNCTION public.company_handbook_publish_revision(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT),
    public.company_handbook_revoke_revision(UUID,UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT),
    public.company_handbook_current_revision(UUID,UUID),public.company_handbook_chunks(UUID,UUID),
    public.company_handbook_admit_revision(UUID,UUID,TEXT),
    public.company_handbook_index_chunk(UUID,UUID,INTEGER,TEXT,TEXT,TEXT,UUID,TEXT,TEXT),
    public.company_handbook_search(UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_handbook_publish_revision(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT),
    public.company_handbook_revoke_revision(UUID,UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT),
    public.company_handbook_current_revision(UUID,UUID),public.company_handbook_chunks(UUID,UUID),
    public.company_handbook_admit_revision(UUID,UUID,TEXT),
    public.company_handbook_index_chunk(UUID,UUID,INTEGER,TEXT,TEXT,TEXT,UUID,TEXT,TEXT),
    public.company_handbook_search(UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
