-- Governed reconciliation for broker copy-on-write workspace clones (y5x).
--
-- The clone table has carried the `reconciliation_required` state since
-- 20260724020000 and the enforce_update trigger has admitted
-- created -> reconciliation_required since 20260724030000, but nothing could
-- ever set it: register writes `created` and teardown writes `torn_down`. A
-- clone that diverged from its parent snapshot therefore had no governed way to
-- say so, which is the ledger half of the acceptance clause "a clone can be
-- diffed and reconciled through the broker".
--
-- This records a divergence and its proof. It does NOT apply the clone's
-- changes back to the parent: CoW addresses write collision, not merge, and the
-- merge itself stays a separate reviewed operation. What lands here is the
-- authoritative statement that a named clone diverged, bound to the two tree
-- digests that prove it.

CREATE OR REPLACE FUNCTION company_vcs_broker_reconcile_workspace_clone(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_generation BIGINT, p_backend TEXT,
    p_clone_workspace_slug TEXT,
    p_parent_digest TEXT, p_clone_digest TEXT,
    p_changes JSONB
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
    v_recorded BOOLEAN;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_generation, p_backend, p_clone_workspace_slug
    );

    IF p_parent_digest !~ '^[0-9a-f]{64}$' OR p_clone_digest !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'Company OS VCS broker clone reconciliation digest is malformed';
    END IF;
    -- Reconciling a clone that matches its parent is meaningless, and accepting
    -- it would let a caller move the state machine with no divergence to show.
    IF p_parent_digest = p_clone_digest THEN
        RAISE EXCEPTION 'Company OS VCS broker clone reconciliation requires a divergence';
    END IF;
    IF jsonb_typeof(p_changes) <> 'object' THEN
        RAISE EXCEPTION 'Company OS VCS broker clone reconciliation evidence must be an object';
    END IF;
    -- The event log is append-only, so an unbounded path list would be a
    -- permanent bloat vector. The caller already truncates; this is the guard
    -- that does not depend on the caller being correct.
    IF jsonb_typeof(p_changes -> 'paths') = 'array'
       AND jsonb_array_length(p_changes -> 'paths') > 200 THEN
        RAISE EXCEPTION 'Company OS VCS broker clone reconciliation evidence is too large';
    END IF;

    -- Idempotent retry: the same divergence recorded twice is a no-op. Checked
    -- against the receipt rather than the row, because the row only carries the
    -- state and cannot distinguish one divergence from another.
    SELECT EXISTS (
        SELECT 1 FROM public.company_vcs_broker_workspace_clone_events e
         WHERE e.company_id = p_company_id
           AND e.clone_workspace_slug = p_clone_workspace_slug
           AND e.kind = 'reconciliation_required'
           AND e.evidence ->> 'parent_digest' = p_parent_digest
           AND e.evidence ->> 'clone_digest' = p_clone_digest
    ) INTO v_recorded;
    IF v_recorded THEN
        RETURN;
    END IF;

    UPDATE public.company_vcs_broker_workspace_clones
       SET state = 'reconciliation_required', updated_at = now()
     WHERE company_id = p_company_id
       AND clone_workspace_slug = p_clone_workspace_slug
       AND state = 'created';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows = 0 THEN
        -- A clone already in reconciliation_required with DIFFERENT digests is a
        -- second, distinct divergence. The state machine has no representation
        -- for that, and silently appending would leave two proofs disagreeing
        -- about which one the state refers to. Fail closed instead.
        IF EXISTS (
            SELECT 1 FROM public.company_vcs_broker_workspace_clones c
             WHERE c.company_id = p_company_id
               AND c.clone_workspace_slug = p_clone_workspace_slug
               AND c.state = 'reconciliation_required'
        ) THEN
            RAISE EXCEPTION
                'Company OS VCS broker workspace clone already has a different recorded divergence';
        END IF;
        RAISE EXCEPTION 'unknown or retired Company OS VCS broker workspace clone for reconciliation';
    END IF;

    INSERT INTO public.company_vcs_broker_workspace_clone_events
        (company_id, clone_workspace_slug, sequence, kind, evidence)
    SELECT p_company_id, p_clone_workspace_slug, COALESCE(MAX(sequence), 0) + 1,
           'reconciliation_required',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_workspace_clone_event.v1',
               'parent_digest', p_parent_digest,
               'clone_digest', p_clone_digest,
               'changes', p_changes
           )
      FROM public.company_vcs_broker_workspace_clone_events
     WHERE company_id = p_company_id AND clone_workspace_slug = p_clone_workspace_slug;
END;
$$;

ALTER FUNCTION company_vcs_broker_reconcile_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,JSONB
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_reconcile_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,JSONB
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_reconcile_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,JSONB
) TO hsm_vcs_broker;
