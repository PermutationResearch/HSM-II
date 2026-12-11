-- Governed teardown for broker copy-on-write workspace clones (y5x). Completes
-- the clone lifecycle: a clone may be retired (created -> torn_down), which the
-- ledger records authoritatively before the filesystem clone is removed. Like
-- every mutation, teardown reasserts the clone's own scoped capability. Identity
-- columns remain immutable; only the state (and updated_at) may change.

CREATE OR REPLACE FUNCTION company_vcs_broker_workspace_clone_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.clone_workspace_slug, NEW.parent_workspace_slug,
        NEW.repository_id, NEW.repository_generation, NEW.task_id, NEW.run_id,
        NEW.agent_id, NEW.generation, NEW.backend, NEW.clone_backend,
        NEW.content_digest, NEW.parent_device, NEW.parent_inode,
        NEW.clone_device, NEW.clone_inode, NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.clone_workspace_slug, OLD.parent_workspace_slug,
        OLD.repository_id, OLD.repository_generation, OLD.task_id, OLD.run_id,
        OLD.agent_id, OLD.generation, OLD.backend, OLD.clone_backend,
        OLD.content_digest, OLD.parent_device, OLD.parent_inode,
        OLD.clone_device, OLD.clone_inode, OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS broker workspace clone identity is immutable';
    END IF;
    IF NEW.state <> OLD.state AND NOT (
        (OLD.state = 'created'
            AND NEW.state IN ('reconciliation_required', 'torn_down'))
        OR (OLD.state = 'reconciliation_required' AND NEW.state = 'torn_down')
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS broker workspace clone transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_vcs_broker_workspace_clones_enforce_update
    BEFORE UPDATE ON company_vcs_broker_workspace_clones
    FOR EACH ROW
    EXECUTE FUNCTION company_vcs_broker_workspace_clone_enforce_update();

-- Retires a clone: transitions the ledger row to torn_down and appends a
-- torn_down event. Idempotent (an already torn-down clone is a no-op). The
-- broker calls this as hsm_vcs_broker; SECURITY DEFINER runs it as the ledger
-- owner so the direct-DML guard admits the write.
CREATE OR REPLACE FUNCTION company_vcs_broker_teardown_workspace_clone(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_generation BIGINT, p_backend TEXT,
    p_clone_workspace_slug TEXT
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
        p_generation, p_backend, p_clone_workspace_slug
    );
    UPDATE public.company_vcs_broker_workspace_clones
       SET state='torn_down', updated_at=now()
     WHERE company_id=p_company_id
       AND clone_workspace_slug=p_clone_workspace_slug
       AND state IN ('created', 'reconciliation_required');
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows = 0 THEN
        -- Already torn down is an idempotent no-op; anything else means the
        -- clone is unknown to this company.
        IF EXISTS (
            SELECT 1 FROM public.company_vcs_broker_workspace_clones c
             WHERE c.company_id=p_company_id
               AND c.clone_workspace_slug=p_clone_workspace_slug
               AND c.state='torn_down'
        ) THEN
            RETURN;
        END IF;
        RAISE EXCEPTION 'unknown Company OS VCS broker workspace clone for teardown';
    END IF;
    INSERT INTO public.company_vcs_broker_workspace_clone_events
        (company_id, clone_workspace_slug, sequence, kind, evidence)
    SELECT p_company_id, p_clone_workspace_slug, COALESCE(MAX(sequence), 0) + 1,
           'torn_down',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_workspace_clone_event.v1'
           )
      FROM public.company_vcs_broker_workspace_clone_events
     WHERE company_id=p_company_id AND clone_workspace_slug=p_clone_workspace_slug;
END;
$$;

ALTER FUNCTION company_vcs_broker_workspace_clone_enforce_update()
    OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_teardown_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_teardown_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_teardown_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
