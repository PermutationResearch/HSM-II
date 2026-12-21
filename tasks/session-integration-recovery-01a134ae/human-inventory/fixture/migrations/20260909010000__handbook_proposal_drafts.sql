-- Immutable handbook drafts and exact human review decisions. An approval
-- record is not activation and does not authorize any external action.
-- Requires PostgreSQL 16's recursive JSON unique-key validation.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_principal_tokens_handbook_identity
    ON public.company_principal_tokens(company_id,id);

CREATE TABLE public.company_handbook_proposals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    submission_key UUID NOT NULL CHECK(submission_key <> '00000000-0000-0000-0000-000000000000'),
    proposal_json TEXT NOT NULL CHECK(octet_length(proposal_json) BETWEEN 1 AND 8388608),
    proposal_digest TEXT NOT NULL CHECK(proposal_digest ~ '^sha256:[0-9a-f]{64}$'),
    base_snapshot_digest TEXT NOT NULL CHECK(base_snapshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    base_document_digest TEXT NOT NULL CHECK(base_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    proposed_document_digest TEXT NOT NULL CHECK(proposed_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    principal_token_id UUID NOT NULL,
    proposed_by TEXT NOT NULL CHECK(octet_length(proposed_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,submission_key),
    FOREIGN KEY(company_id,task_id) REFERENCES public.tasks(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,task_id,run_id)
        REFERENCES public.agent_runs_stored(company_id,task_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,principal_token_id)
        REFERENCES public.company_principal_tokens(company_id,id) ON DELETE RESTRICT
);

ALTER TABLE public.company_handbook_proposals ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_handbook_proposals FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_handbook_proposals
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());
CREATE TRIGGER handbook_proposal_direct_dml
    BEFORE INSERT ON public.company_handbook_proposals
    FOR EACH ROW EXECUTE FUNCTION public.company_review_direct_dml_guard();
CREATE TRIGGER handbook_proposal_immutable
    BEFORE UPDATE OR DELETE ON public.company_handbook_proposals
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_immutable_guard();

-- Reconstruct the complete replacement diff rather than accepting a caller's
-- self-consistent but misleading patch. Preserve BOM, CRLF, and EOF markers.
CREATE FUNCTION public.company_handbook_replacement_diff(p_before TEXT,p_after TEXT)
RETURNS TEXT LANGUAGE plpgsql IMMUTABLE STRICT
SET search_path=pg_catalog,public AS $$
DECLARE
    old_lines TEXT[]; new_lines TEXT[]; old_block TEXT; new_block TEXT;
    path TEXT := 'BOARD_MINUTES_HANDBOOK.md';
BEGIN
    old_lines := string_to_array(CASE WHEN right(p_before,1)=E'\n'
        THEN left(p_before,-1) ELSE p_before END,E'\n');
    new_lines := string_to_array(CASE WHEN right(p_after,1)=E'\n'
        THEN left(p_after,-1) ELSE p_after END,E'\n');
    -- Empty content has zero lines; a lone newline has one empty line.
    IF p_before=E'\n' THEN old_lines:=ARRAY['']; END IF;
    IF p_after=E'\n' THEN new_lines:=ARRAY['']; END IF;
    SELECT COALESCE(string_agg('-'||line||E'\n','' ORDER BY n),'') INTO old_block
        FROM unnest(old_lines) WITH ORDINALITY lines(line,n);
    SELECT COALESCE(string_agg('+'||line||E'\n','' ORDER BY n),'') INTO new_block
        FROM unnest(new_lines) WITH ORDINALITY lines(line,n);
    IF p_before<>'' AND right(p_before,1)<>E'\n' THEN
        old_block:=old_block||E'\\ No newline at end of file\n';
    END IF;
    IF p_after<>'' AND right(p_after,1)<>E'\n' THEN
        new_block:=new_block||E'\\ No newline at end of file\n';
    END IF;
    RETURN 'diff --git a/'||path||' b/'||path||E'\n--- a/'||path||E'\n+++ b/'||path||
        E'\n@@ -'||CASE WHEN p_before='' THEN '0,0' ELSE '1,'||cardinality(old_lines) END||
        ' +'||CASE WHEN p_after='' THEN '0,0' ELSE '1,'||cardinality(new_lines) END||
        E' @@\n'||old_block||new_block;
END $$;

CREATE FUNCTION public.company_handbook_validate_proposal(p_raw TEXT,p_digest TEXT)
RETURNS JSONB LANGUAGE plpgsql IMMUTABLE
SET search_path=pg_catalog,public AS $$
DECLARE
    proposal JSONB; snapshot JSONB; rebuilt JSONB; files JSONB:='[]';
    source JSONB; proposed JSONB; evidence JSONB; before TEXT; patch TEXT;
    snapshot_raw TEXT; snapshot_digest TEXT; content TEXT; record JSONB;
    paths TEXT[]:=ARRAY['BOARD_MINUTES_HANDBOOK.md','workflows/board-minutes.json',
        'policies/document-governance.json','policies/communication-approval.json',
        'approval-rules/consequential-actions.json'];
    i INTEGER;
BEGIN
    IF (octet_length(p_raw) BETWEEN 1 AND 8388608) IS NOT TRUE
       OR p_digest IS DISTINCT FROM 'sha256:'||encode(sha256(convert_to(p_raw,'UTF8')),'hex')
       OR (p_raw IS JSON OBJECT WITH UNIQUE KEYS) IS NOT TRUE THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    proposal:=p_raw::jsonb;
    snapshot_raw:=proposal#>>'{base_snapshot,snapshot_json}';
    IF (octet_length(snapshot_raw) BETWEEN 1 AND 4194304) IS NOT TRUE
       OR (snapshot_raw IS JSON OBJECT WITH UNIQUE KEYS) IS NOT TRUE THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    snapshot:=snapshot_raw::jsonb;
    snapshot_digest:='sha256:'||encode(sha256(convert_to(snapshot_raw,'UTF8')),'hex');
    FOR i IN 1..5 LOOP
        source:=snapshot->'files'->(i-1);
        content:=source->>'text';
        IF jsonb_typeof(source->'text') IS DISTINCT FROM 'string'
           OR octet_length(content)>131072 THEN
            RAISE EXCEPTION 'handbook proposal integrity mismatch';
        END IF;
        record:=jsonb_build_object('path',paths[i],'bytes',octet_length(content),
            'digest','sha256:'||encode(sha256(convert_to(content,'UTF8')),'hex'),'text',content);
        IF source IS DISTINCT FROM record THEN
            RAISE EXCEPTION 'handbook proposal integrity mismatch';
        END IF;
        files:=files||jsonb_build_array(record);
    END LOOP;
    IF snapshot IS DISTINCT FROM jsonb_build_object(
        'schema','hsm.company_os.workflow_knowledge.v1','workflow','gestion-velora-board-minutes',
        'authority','reference_only','files',files) THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    before:=files->0->>'text';
    content:=proposal#>>'{document,proposed,text}';
    IF jsonb_typeof(proposal#>'{document,proposed,text}') IS DISTINCT FROM 'string'
       OR octet_length(content)>131072 OR content=before THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    proposed:=jsonb_build_object('bytes',octet_length(content),
        'digest','sha256:'||encode(sha256(convert_to(content,'UTF8')),'hex'),'text',content);
    patch:=public.company_handbook_replacement_diff(before,content);
    content:=proposal#>>'{evidence,text}';
    IF jsonb_typeof(proposal#>'{evidence,text}') IS DISTINCT FROM 'string'
       OR octet_length(content)>65536
       OR btrim(content,E' \t\n\r\f\013'||U&'\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000\FEFF')='' THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    evidence:=jsonb_build_object('bytes',octet_length(content),
        'digest','sha256:'||encode(sha256(convert_to(content,'UTF8')),'hex'),
        'text',content,'verification','not_verified');
    rebuilt:=jsonb_build_object('schema','hsm.company_os.handbook_proposal.v1',
        'workflow','gestion-velora-board-minutes','authority','proposal_only','status','draft_not_approved',
        'base_snapshot',jsonb_build_object('digest',snapshot_digest,'snapshot_json',snapshot_raw),
        'document',jsonb_build_object('path',paths[1],'base_digest',files->0->>'digest','proposed',proposed),
        'diff',jsonb_build_object('format','unified',
            'digest','sha256:'||encode(sha256(convert_to(patch,'UTF8')),'hex'),'text',patch),
        'evidence',evidence);
    IF proposal IS DISTINCT FROM rebuilt THEN
        RAISE EXCEPTION 'handbook proposal integrity mismatch';
    END IF;
    RETURN rebuilt;
END $$;

CREATE FUNCTION public.company_handbook_submit_proposal(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_submission_key UUID,
    p_proposal_json TEXT,p_proposal_digest TEXT,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE proposal JSONB; stored public.company_handbook_proposals%ROWTYPE;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook submission requires an exact signed tenant context';
    END IF;
    IF p_principal_token_id IS NULL OR p_actor IS NULL
       OR (octet_length(p_actor) BETWEEN 1 AND 256) IS NOT TRUE
       OR (length(btrim(p_principal_token)) BETWEEN 16 AND 512) IS NOT TRUE
       OR NOT EXISTS(SELECT 1 FROM public.company_authenticate_principal_token(
            p_company_id,encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'),FALSE) auth
            WHERE auth.token_id=p_principal_token_id AND auth.principal=p_actor) THEN
        RAISE EXCEPTION 'handbook submission requires a valid bound principal bearer';
    END IF;
    IF NOT EXISTS(SELECT 1 FROM public.agent_runs run
        JOIN public.tasks task ON task.company_id=run.company_id AND task.id=run.task_id
        WHERE run.company_id=p_company_id AND run.task_id=p_task_id AND run.id=p_run_id) THEN
        RAISE EXCEPTION 'handbook submission requires an exact task/run';
    END IF;
    proposal:=public.company_handbook_validate_proposal(p_proposal_json,p_proposal_digest);
    INSERT INTO public.company_handbook_proposals(company_id,task_id,run_id,submission_key,
        proposal_json,proposal_digest,base_snapshot_digest,base_document_digest,
        proposed_document_digest,principal_token_id,proposed_by)
    VALUES(p_company_id,p_task_id,p_run_id,p_submission_key,p_proposal_json,p_proposal_digest,
        proposal#>>'{base_snapshot,digest}',proposal#>>'{document,base_digest}',
        proposal#>>'{document,proposed,digest}',p_principal_token_id,p_actor)
    ON CONFLICT(company_id,submission_key) DO NOTHING;
    SELECT * INTO STRICT stored FROM public.company_handbook_proposals
        WHERE company_id=p_company_id AND submission_key=p_submission_key;
    IF stored.task_id IS DISTINCT FROM p_task_id OR stored.run_id IS DISTINCT FROM p_run_id
       OR stored.proposal_json IS DISTINCT FROM p_proposal_json
       OR stored.proposal_digest IS DISTINCT FROM p_proposal_digest
       OR stored.principal_token_id IS DISTINCT FROM p_principal_token_id
       OR stored.proposed_by IS DISTINCT FROM p_actor THEN
        RAISE EXCEPTION 'handbook submission key owns a different immutable proposal';
    END IF;
    RETURN stored.id;
END $$;

ALTER TABLE public.company_handbook_proposals OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_replacement_diff(TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_validate_proposal(TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_submit_proposal(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;
REVOKE ALL ON public.company_handbook_proposals FROM PUBLIC,hsm_company_runtime;
GRANT SELECT ON public.company_handbook_proposals TO hsm_company_runtime;
GRANT SELECT ON public.agent_runs TO hsm_review_ledger_owner;
GRANT EXECUTE ON FUNCTION public.company_retention_cutoff(UUID,TEXT) TO hsm_review_ledger_owner;
REVOKE ALL ON FUNCTION public.company_handbook_replacement_diff(TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_handbook_validate_proposal(TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_handbook_submit_proposal(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_handbook_submit_proposal(UUID,UUID,UUID,UUID,TEXT,TEXT,UUID,TEXT,TEXT)
    TO hsm_company_runtime;

CREATE TABLE public.company_handbook_decisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    proposal_id UUID NOT NULL,
    decision_key UUID NOT NULL CHECK(decision_key <> '00000000-0000-0000-0000-000000000000'),
    decision TEXT NOT NULL CHECK(decision IN ('approved','rejected')),
    proposal_digest TEXT NOT NULL CHECK(proposal_digest ~ '^sha256:[0-9a-f]{64}$'),
    base_snapshot_digest TEXT NOT NULL CHECK(base_snapshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    base_document_digest TEXT NOT NULL CHECK(base_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    proposed_document_digest TEXT NOT NULL CHECK(proposed_document_digest ~ '^sha256:[0-9a-f]{64}$'),
    decided_principal_token_id UUID NOT NULL,
    decided_by TEXT NOT NULL CHECK(octet_length(decided_by) BETWEEN 1 AND 256),
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,proposal_id),
    UNIQUE(company_id,decision_key),
    FOREIGN KEY(company_id,proposal_id)
        REFERENCES public.company_handbook_proposals(company_id,id) ON DELETE RESTRICT,
    FOREIGN KEY(company_id,decided_principal_token_id)
        REFERENCES public.company_review_human_authorities(company_id,principal_token_id) ON DELETE RESTRICT
);
ALTER TABLE public.company_handbook_decisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_handbook_decisions FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_handbook_decisions
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());
CREATE TRIGGER handbook_decision_direct_dml
    BEFORE INSERT ON public.company_handbook_decisions
    FOR EACH ROW EXECUTE FUNCTION public.company_review_direct_dml_guard();
CREATE TRIGGER handbook_decision_immutable
    BEFORE UPDATE OR DELETE ON public.company_handbook_decisions
    FOR EACH ROW EXECUTE FUNCTION public.company_review_delivery_immutable_guard();

CREATE FUNCTION public.company_handbook_decide_proposal(
    p_company_id UUID,p_proposal_id UUID,p_proposal_digest TEXT,
    p_base_snapshot_digest TEXT,p_base_document_digest TEXT,p_decision_key UUID,
    p_decision TEXT,p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE proposal public.company_handbook_proposals%ROWTYPE;
    stored public.company_handbook_decisions%ROWTYPE;
    human public.company_review_human_authorities%ROWTYPE;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'handbook decision requires an exact signed tenant context';
    END IF;
    -- Serialize against revocation before checking liveness. The authority row
    -- lock is held through the decision insert, so a revocation cannot commit
    -- while this decision is waiting on the proposal row.
    SELECT * INTO human FROM public.company_review_human_authorities
        WHERE company_id=p_company_id AND principal_token_id=p_principal_token_id
        FOR UPDATE;
    IF human.company_id IS NULL THEN
        RAISE EXCEPTION 'handbook decision requires a live human owner/admin bearer';
    END IF;
    -- Recheck live human authority even for idempotent replays. A human-sounding
    -- principal name or owner-role workforce agent is not human attestation.
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_decision_key IS NULL OR p_decision_key='00000000-0000-0000-0000-000000000000'
       OR (p_decision IN ('approved','rejected')) IS NOT TRUE
       OR (octet_length(p_reason) BETWEEN 1 AND 4096) IS NOT TRUE
       OR btrim(p_reason,E' \t\n\r\f\013'||U&'\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000\FEFF')='' THEN
        RAISE EXCEPTION 'handbook decision requires a bounded reason, decision and replay key';
    END IF;
    SELECT * INTO proposal FROM public.company_handbook_proposals
        WHERE company_id=p_company_id AND id=p_proposal_id FOR UPDATE;
    IF proposal.id IS NULL OR proposal.proposal_digest IS DISTINCT FROM p_proposal_digest
       OR proposal.base_snapshot_digest IS DISTINCT FROM p_base_snapshot_digest
       OR proposal.base_document_digest IS DISTINCT FROM p_base_document_digest THEN
        RAISE EXCEPTION 'handbook decision must identify the exact proposal and base revision';
    END IF;
    IF EXISTS(SELECT 1 FROM public.company_handbook_decisions
        WHERE company_id=p_company_id AND proposal_id=p_proposal_id
          AND decision_key<>p_decision_key) THEN
        RAISE EXCEPTION 'handbook proposal already has a decision; prepare a new proposal for another review';
    END IF;
    INSERT INTO public.company_handbook_decisions(company_id,proposal_id,decision_key,decision,
        proposal_digest,base_snapshot_digest,base_document_digest,proposed_document_digest,
        decided_principal_token_id,decided_by,reason)
    VALUES(p_company_id,p_proposal_id,p_decision_key,p_decision,proposal.proposal_digest,
        proposal.base_snapshot_digest,proposal.base_document_digest,proposal.proposed_document_digest,
        p_principal_token_id,p_actor,p_reason)
    ON CONFLICT(company_id,decision_key) DO NOTHING;
    SELECT * INTO STRICT stored FROM public.company_handbook_decisions
        WHERE company_id=p_company_id AND decision_key=p_decision_key;
    IF stored.proposal_id IS DISTINCT FROM p_proposal_id
       OR stored.decision IS DISTINCT FROM p_decision
       OR stored.decided_principal_token_id IS DISTINCT FROM p_principal_token_id
       OR stored.decided_by IS DISTINCT FROM p_actor OR stored.reason IS DISTINCT FROM p_reason THEN
        RAISE EXCEPTION 'handbook decision key owns a different immutable decision';
    END IF;
    -- No active-knowledge pointer or filesystem publication is changed here.
    -- Activation must separately check this decision and the then-current base.
    RETURN stored.id;
END $$;

-- SELECT FOR UPDATE requires UPDATE privilege on at least one column. The
-- existing immutable trigger still refuses actual authority UPDATE/DELETE.
GRANT UPDATE(principal_token_id) ON public.company_review_human_authorities
    TO hsm_review_ledger_owner;

ALTER TABLE public.company_handbook_decisions OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_handbook_decide_proposal(UUID,UUID,TEXT,TEXT,TEXT,UUID,TEXT,UUID,TEXT,TEXT,TEXT)
    OWNER TO hsm_review_ledger_owner;
REVOKE ALL ON public.company_handbook_decisions FROM PUBLIC,hsm_company_runtime;
GRANT SELECT ON public.company_handbook_decisions TO hsm_company_runtime;
REVOKE ALL ON FUNCTION public.company_handbook_decide_proposal(UUID,UUID,TEXT,TEXT,TEXT,UUID,TEXT,UUID,TEXT,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_handbook_decide_proposal(UUID,UUID,TEXT,TEXT,TEXT,UUID,TEXT,UUID,TEXT,TEXT,TEXT)
    TO hsm_company_runtime;
