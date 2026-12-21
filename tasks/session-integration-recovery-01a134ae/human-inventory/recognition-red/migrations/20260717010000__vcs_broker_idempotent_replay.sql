-- Serialize initial provisioning by logical workspace and expose only the
-- minimum broker-role proof needed for exact replay/conflict decisions.

-- Request-derived private paths live in one broker vault, not one company
-- directory. Global uniqueness prevents two tenants from aliasing the same
-- stage/import/publication reconciliation names.
CREATE UNIQUE INDEX uq_company_vcs_broker_publication_request_id
    ON company_vcs_broker_publications (request_id);

CREATE OR REPLACE FUNCTION company_vcs_broker_classify_provision(
    p_capability_hash TEXT,
    p_company_id UUID, p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT
) RETURNS TABLE (
    existing_request_id UUID,
    existing_state TEXT,
    existing_workspace_slug TEXT,
    existing_content_digest TEXT,
    existing_vcs_commit_id TEXT,
    existing_vcs_change_id TEXT,
    existing_successor_device BIGINT,
    existing_successor_inode BIGINT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    RETURN QUERY
    SELECT p.request_id, p.state, p.workspace_slug, p.content_digest,
           p.vcs_commit_id, p.vcs_change_id,
           p.successor_device, p.successor_inode
      FROM public.company_vcs_broker_publications p
     WHERE p.company_id=p_company_id
       AND p.repository_id=p_repository_id
       AND p.repository_generation=p_repository_generation
       AND p.task_id=p_task_id AND p.run_id=p_run_id
       AND p.agent_id=p_agent_id
       AND p.workspace_generation=p_workspace_generation
       AND p.backend=p_backend AND p.workspace_slug=p_workspace_slug
     ORDER BY p.created_at DESC, p.request_id DESC
     LIMIT 1;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_stage_cleanup_state(
    p_request_id UUID
) RETURNS TEXT
LANGUAGE sql SECURITY DEFINER STABLE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN count(*)=0 THEN 'orphan'
        WHEN count(*)=1 THEN max(state)
        ELSE 'ambiguous'
    END
      FROM public.company_vcs_broker_publications
     WHERE request_id=p_request_id
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_mark_completed_integrity_failure(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_error_class TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    IF p_error_class !~ '^[a-z0-9_]{1,64}$' THEN
        RAISE EXCEPTION 'invalid VCS broker integrity error class';
    END IF;
    UPDATE public.company_vcs_broker_publications
       SET state='reconciliation_required', last_error_class=p_error_class,
           updated_at=now(), completed_at=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND repository_id=p_repository_id
       AND repository_generation=p_repository_generation
       AND task_id=p_task_id AND run_id=p_run_id AND agent_id=p_agent_id
       AND workspace_generation=p_workspace_generation
       AND backend=p_backend AND workspace_slug=p_workspace_slug
       AND state='completed';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, error_class, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'reconciliation_required', p_error_class,
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'boundary', 'completed_replay_integrity'
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

-- Completed evidence is immutable, but later filesystem drift must be able to
-- move the row back to explicit reconciliation rather than return false success.
CREATE OR REPLACE FUNCTION company_vcs_broker_publication_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.request_id, NEW.repository_id,
        NEW.repository_generation, NEW.task_id, NEW.run_id, NEW.agent_id,
        NEW.workspace_generation, NEW.workspace_slug, NEW.backend,
        NEW.content_digest, NEW.vcs_commit_id, NEW.vcs_change_id,
        NEW.successor_device, NEW.successor_inode,
        NEW.predecessor_device, NEW.predecessor_inode, NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.request_id, OLD.repository_id,
        OLD.repository_generation, OLD.task_id, OLD.run_id, OLD.agent_id,
        OLD.workspace_generation, OLD.workspace_slug, OLD.backend,
        OLD.content_digest, OLD.vcs_commit_id, OLD.vcs_change_id,
        OLD.successor_device, OLD.successor_inode,
        OLD.predecessor_device, OLD.predecessor_inode, OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS broker publication identity is immutable';
    END IF;
    IF NEW.state <> OLD.state AND NOT (
        (OLD.state = 'prepared' AND NEW.state IN (
            'published', 'reconciliation_required', 'commit_outcome_unverified'
        ))
        OR (OLD.state = 'published' AND NEW.state IN (
            'completed', 'reconciliation_required', 'commit_outcome_unverified'
        ))
        OR (OLD.state = 'commit_outcome_unverified' AND NEW.state IN (
            'published', 'reconciliation_required', 'completed'
        ))
        OR (OLD.state = 'reconciliation_required'
            AND NEW.state IN ('published', 'completed'))
        OR (OLD.state = 'completed' AND NEW.state = 'reconciliation_required')
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS broker publication transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

ALTER FUNCTION company_vcs_broker_classify_provision(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_stage_cleanup_state(UUID)
    OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_mark_completed_integrity_failure(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;

REVOKE ALL ON FUNCTION company_vcs_broker_classify_provision(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_stage_cleanup_state(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_mark_completed_integrity_failure(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) FROM PUBLIC;

GRANT EXECUTE ON FUNCTION company_vcs_broker_classify_provision(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_stage_cleanup_state(UUID)
    TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_mark_completed_integrity_failure(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
