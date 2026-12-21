-- Broker-only startup recovery view. This deliberately exposes immutable proof
-- evidence but never the workspace mutation capability hash.

CREATE OR REPLACE FUNCTION company_vcs_broker_list_recoverable_publications(
    p_limit INTEGER
) RETURNS TABLE (
    company_id UUID,
    request_id UUID,
    repository_id UUID,
    repository_generation BIGINT,
    task_id UUID,
    run_id UUID,
    agent_id TEXT,
    workspace_generation BIGINT,
    workspace_slug TEXT,
    backend TEXT,
    state TEXT,
    content_digest TEXT,
    vcs_commit_id TEXT,
    vcs_change_id TEXT,
    successor_device BIGINT,
    successor_inode BIGINT,
    predecessor_device BIGINT,
    predecessor_inode BIGINT,
    last_error_class TEXT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_limit < 1 OR p_limit > 1001 THEN
        RAISE EXCEPTION 'invalid VCS broker recovery batch limit';
    END IF;
    RETURN QUERY
    SELECT p.company_id, p.request_id, p.repository_id,
           p.repository_generation, p.task_id, p.run_id, p.agent_id,
           p.workspace_generation, p.workspace_slug, p.backend, p.state,
           p.content_digest, p.vcs_commit_id, p.vcs_change_id,
           p.successor_device, p.successor_inode,
           p.predecessor_device, p.predecessor_inode, p.last_error_class
      FROM public.company_vcs_broker_publications p
     WHERE p.state IN (
         'prepared', 'published', 'reconciliation_required',
         'commit_outcome_unverified'
     )
     ORDER BY p.updated_at, p.company_id, p.request_id
     LIMIT p_limit;
END;
$$;

ALTER FUNCTION company_vcs_broker_list_recoverable_publications(INTEGER)
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_list_recoverable_publications(INTEGER)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_list_recoverable_publications(INTEGER)
    TO hsm_vcs_broker;

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_record_published(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    UPDATE public.company_vcs_broker_publications
       SET state='published', updated_at=now(), last_error_class=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND (
           state IN ('prepared', 'reconciliation_required')
           OR (state='commit_outcome_unverified'
               AND last_error_class='published_commit_outcome_unverified')
       );
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'published',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
     FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND NOT EXISTS (
           SELECT 1 FROM public.company_vcs_broker_publication_events existing
            WHERE existing.company_id=p_company_id
              AND existing.request_id=p_request_id
              AND existing.kind='published'
       );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_complete(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    UPDATE public.company_vcs_broker_publications
       SET state='completed', updated_at=now(), completed_at=now(),
           last_error_class=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND (
           state='published'
           OR (state='commit_outcome_unverified'
               AND last_error_class='completed_commit_outcome_unverified')
       );
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'completed',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
     FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND NOT EXISTS (
           SELECT 1 FROM public.company_vcs_broker_publication_events existing
            WHERE existing.company_id=p_company_id
              AND existing.request_id=p_request_id
              AND existing.kind='completed'
       );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_mark_reconciliation(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT,
    p_error_class TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    IF p_error_class !~ '^[a-z0-9_]{1,128}$' THEN
        RAISE EXCEPTION 'invalid VCS broker recovery error class';
    END IF;
    UPDATE public.company_vcs_broker_publications
       SET state='reconciliation_required', updated_at=now(),
           completed_at=NULL, last_error_class=p_error_class
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND state IN ('prepared', 'published', 'commit_outcome_unverified');
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, error_class, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'reconciliation_required', p_error_class,
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

ALTER FUNCTION company_vcs_broker_recovery_record_published(
    UUID,UUID,TEXT,BIGINT,BIGINT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_recovery_complete(
    UUID,UUID,TEXT,BIGINT,BIGINT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_recovery_mark_reconciliation(
    UUID,UUID,TEXT,BIGINT,BIGINT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_record_published(
    UUID,UUID,TEXT,BIGINT,BIGINT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_complete(
    UUID,UUID,TEXT,BIGINT,BIGINT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_mark_reconciliation(
    UUID,UUID,TEXT,BIGINT,BIGINT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_record_published(
    UUID,UUID,TEXT,BIGINT,BIGINT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_complete(
    UUID,UUID,TEXT,BIGINT,BIGINT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_mark_reconciliation(
    UUID,UUID,TEXT,BIGINT,BIGINT,TEXT
) TO hsm_vcs_broker;
